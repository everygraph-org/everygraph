use super::*;

// ---- The registry -------------------------------------------------------------------

/// Toy operations, declared as a crate of algorithms declares one: a kernel and an
/// entry. Each node's weighted degree, by an edge property or 1 an entry, plus `add`.
mod toy {
    use everygraph_core::{Memory, NodeArray};
    use everygraph_kernels::edge_map::{Error, Source, all, one_segment, one_segment_mut};
    use everygraph_kernels::operation::{
        Arg, Args, Bytes, Capabilities, Category, Column, ColumnSpec, Counts, Entry, First, Holder,
        Kernel, KernelInput, Needs, Output, Param, Pass, Range, Representation, ResultColumnType,
        Returns, Schema, Times, Usage, Work, kind,
    };

    /// Bytes the toy declares per worker.
    pub(super) const PER_WORKER: u64 = 1 << 20;

    static PARAMS: [Param; 2] = [
        Param::property(
            "weight",
            "the edge property each entry weighs; 1 when unset",
        ),
        Param::int("add", 0, "what each node gains").range(Range::Whole(-10, 10)),
    ];

    const WEIGHT: Arg<kind::Property> = Arg::new(&PARAMS, "weight");
    const ADD: Arg<kind::Int> = Arg::new(&PARAMS, "add");

    pub(super) static TOY: Entry = Entry::new(
        "toy",
        Category::Structure,
        "each node's weighted degree, plus a number",
        Returns::Fixed(Schema::nodes(
            &[ColumnSpec::new("toy", ResultColumnType::F64, "a toy")],
            First::Highest("toy"),
        )),
        work,
        &Toy,
    )
    .params(&PARAMS)
    .needs(|args, _| {
        Ok(match args.get(WEIGHT) {
            Some(_) => Needs::OUT.with(Representation::Property, Usage::Needs),
            None => Needs::OUT,
        })
    });

    /// The toy, with state of no bound.
    const NO_BOUND: Entry = Entry::new(
        "unbounded",
        Category::Structure,
        "the toy, with state of no bound",
        Returns::Fixed(Schema::nodes(
            &[ColumnSpec::new("toy", ResultColumnType::F64, "a toy")],
            First::Highest("toy"),
        )),
        |_, _| work_of(vec![Holder::unknown("anything", &["toy"])]),
        &Toy,
    );

    /// The toy, stable, with state of no bound: refused.
    pub(super) static UNBOUNDED: Entry = NO_BOUND.sheet(Capabilities::STABLE);

    /// The toy, experimental, with state of no bound.
    pub(super) static LOOSE: Entry = NO_BOUND;

    /// The toy with an elastic holder: 4 bytes a node at least, 40 in memory at most,
    /// 400 on scratch at most.
    pub(super) static SPILLING: Entry = Entry::new(
        "spilling",
        Category::Structure,
        "the toy, with an elastic holder",
        Returns::Fixed(Schema::nodes(
            &[ColumnSpec::new("toy", ResultColumnType::F64, "a toy")],
            First::Highest("toy"),
        )),
        |_, _| {
            work_of(vec![Holder::elastic(
                "runs",
                Bytes::nodes(4),
                Bytes::nodes(40),
                Bytes::nodes(400),
                &["toy"],
            )])
        },
        &Toy,
    );

    fn work(_: &Args, _: &Counts) -> Work {
        work_of(vec![
            Holder::exact("column", Bytes::nodes(8), &["toy"]),
            Holder::upper("sums", Bytes::ZERO.and_workers(PER_WORKER)),
        ])
    }

    /// The toy's one scan, holding `holders`.
    fn work_of(holders: Vec<Holder>) -> Work {
        let passes = vec![Pass::scan("degrees", Times::exactly(1))];
        Work::one("count", holders, 1, passes)
    }

    struct Toy;

    impl Kernel for Toy {
        fn run<S: Source>(
            &self,
            args: &Args,
            lanes: &KernelInput<'_, '_, '_, S>,
            memory: &Memory,
        ) -> Result<Output, Error> {
            let n = lanes.out.nodes() as usize;
            let mut out = NodeArray::try_from_fn(memory, "toy", n, |_| 0.0_f64)?;
            let add = args.get(ADD) as f64;
            let weights = lanes.weights[0].map(one_segment).transpose()?;
            lanes.out.scan(
                one_segment_mut(&mut out)?,
                all,
                |(): &mut (), o, i, row, _| {
                    let w =
                        weights.map_or(row.list.len() as f64, |w| w[row.entries()].iter().sum());
                    o[i] = w + add;
                },
            )?;
            Ok(Output::column("toy", Column::F64(out)))
        }
    }
}

/// Adding an operation is its kernel, its entry and one line of a list: the listing
/// shows it, the registry checks its values, the planner plans it with its per-worker
/// state and the engine runs it, with no code of its own. One that reads an edge
/// property gets it as its lanes' weights.
#[test]
fn a_toy_operation_is_listed_planned_and_run_from_its_entry() {
    let mut all = everygraph_engine::operations();
    all.push(&toy::TOY);
    let listed = everygraph_engine::list(all);
    let toy = listed.iter().find(|l| l.entry.name == "toy").unwrap();
    assert_eq!(toy.entry.params[0].name, "weight");
    assert_eq!(toy.undirected[0].name, "toy");
    let err = toy::TOY.call([("add", Arg::Int(11))]).unwrap_err();
    assert_eq!(err.to_string(), "add must be between -10 and 10, not 11");

    let s = small();
    let call = toy::TOY.call([("add", Arg::Int(-2))]).unwrap();
    let at = |t| Force {
        threads: Some(threads(t)),
        ..Force::default()
    };
    let (plan, got, peak) = planned(&s, &call, PLENTY, at(1), &mut Session::new());
    let degrees: Vec<f64> = s
        .out
        .offsets
        .windows(2)
        .map(|w| (w[1] - w[0]) as f64)
        .collect();
    let expected: Vec<u64> = degrees.iter().map(|d| (d - 2.0).to_bits()).collect();
    assert_eq!(got.unwrap()[2..], expected[..]);
    assert_eq!(
        json(&plan.to_json())["parameters"]["add"].as_f64(),
        Some(-2.0),
        "{plan:?}"
    );
    assert!(peak + s.graph().held <= plan.peak_bytes());
    let three = planner::plan(&call, &s.graph(), &machine(), &request(PLENTY, at(3))).unwrap();
    assert!(three.peak_bytes() >= plan.peak_bytes() + 2 * toy::PER_WORKER);

    // An edge property: the lanes carry its values; a graph file has none to give.
    let weighed = toy::TOY
        .call([("weight", Arg::Text("w".to_owned())), ("add", Arg::Int(1))])
        .unwrap();
    let plan = planner::plan(&weighed, &s.graph(), &machine(), &request(PLENTY, at(1))).unwrap();
    assert_eq!(plan.refusal().map(|r| r.error), Some("Unsupported"));
    let memory = Memory::unlimited();
    let csr = s.out.csr();
    let entries = s.out.targets.len();
    let w = everygraph_core::NodeArray::try_from_fn(&memory, "w", entries, |e| {
        if e == 0 { 4.0 } else { 0.5 }
    })
    .unwrap();
    let run_with = |weights| {
        par::with_threads(threads(1), || {
            EdgeMap::with(&csr, &memory, Settings::default(), |p| {
                let lanes = run::KernelInput::out(&p, false).weighted([weights, None]);
                run::run(&weighed, &lanes, &memory).map(|o| bits(&o))
            })
        })
        .unwrap()
    };
    assert!(matches!(run_with(None), Err(RunError::Unsupported(_))));
    let sums: Vec<u64> = s
        .out
        .offsets
        .windows(2)
        .map(|r| {
            let range = r[0] as usize..r[1] as usize;
            let total: f64 = range.map(|e| if e == 0 { 4.0 } else { 0.5 }).sum();
            (total + 1.0).to_bits()
        })
        .collect();
    assert_eq!(run_with(Some(&w)).unwrap()[2..], sums[..]);
}

/// A stable entry whose state has no bound is refused; an experimental one plans
/// without a bound. Each holder is listed in its stage with its least and its most; an
/// elastic holder plans with its least, reaches its most when the budget has room, and
/// writes the rest to scratch.
#[test]
fn holders_plan_as_their_range_says() {
    let s = small();
    let g = s.graph();
    let n = u64::from(g.nodes);
    let plan = |entry: &'static everygraph_kernels::operation::Entry, budget| {
        let call = entry.call([]).unwrap();
        planner::plan(&call, &g, &machine(), &request(budget, Force::default())).unwrap()
    };
    let refused = plan(&toy::UNBOUNDED, PLENTY);
    let r = refused.refusal().unwrap();
    assert_eq!(r.error, "Unsupported");
    assert_eq!(r.cause, Cause::Cannot(planner::CannotRun::NoBound));
    let toy = plan(&toy::TOY, PLENTY);
    let spilling = plan(&toy::SPILLING, PLENTY);
    assert!(spilling.fits() && spilling.bounded());
    // 4 bytes a node in place of the toy's 8 and its workers' sums.
    let ledger = |p: &Plan| p.peak_bytes() - p.reserve();
    let toy_state = ledger(&toy) - toy::PER_WORKER * toy.threads().get() as u64;
    assert_eq!(ledger(&spilling) + 4 * n, toy_state);
    assert_eq!(spilling.scratch_bytes(), 400 * n);
    let holder = |p: &Plan, name| {
        let stage = p.stages().last().unwrap();
        *stage.holders.iter().find(|h| h.name == name).unwrap()
    };
    let runs = holder(&spilling, "runs");
    assert_eq!((runs.least, runs.most), (4 * n, Some(40 * n)));
    assert!(runs.elastic && runs.reclaimable);
    let column = holder(&toy, "column");
    assert_eq!((column.least, column.most), (8 * n, Some(8 * n)));
    let sums = holder(&toy, "sums");
    let workers = toy::PER_WORKER * toy.threads().get() as u64;
    assert_eq!((sums.least, sums.most), (0, Some(workers)));
    assert!(!column.elastic && !sums.elastic && !sums.reclaimable);
    assert_eq!(
        toy.stages()
            .last()
            .unwrap()
            .holders
            .last()
            .map(|h| (h.name, h.most)),
        Some(("memory outside the ledger", Some(toy.reserve())))
    );
    // At the high end the elastic holder takes its most, with the reserve for it.
    let doc = json(&spilling.to_json());
    assert_eq!(doc["estimate"]["scratch_bytes"]["high"], 400 * n);
    let peak = &doc["estimate"]["peak_memory_bytes"];
    assert_eq!(peak["value"], spilling.peak_bytes());
    let high = spilling.high_bytes().unwrap();
    assert!(high >= spilling.peak_bytes() + 36 * n, "{high}");
    assert_eq!(peak["high"], high);
    let runs = doc["holders"]
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["name"] == "runs")
        .unwrap();
    assert_eq!(
        runs,
        &json(&format!(
            r#"{{"name":"runs","stage":"spilling","least_bytes":{},"most_bytes":{},
                "elastic":true,"reclaimable":true,"counted":false}}"#,
            4 * n,
            40 * n
        ))
    );
    // In a budget of its least, it fits, and takes no more than the budget.
    let tight = plan(&toy::SPILLING, spilling.peak_bytes());
    let doc = json(&tight.to_json());
    assert!(tight.fits());
    assert_eq!(
        doc["estimate"]["peak_memory_bytes"]["high"],
        tight.peak_bytes()
    );
    // Without a bound, a holder has no most, and the run may take the whole budget.
    let p = plan(&toy::LOOSE, 1 << 30);
    assert!(!p.bounded() && p.fits());
    assert_eq!(p.high_bytes(), None);
    let doc = json(&p.to_json());
    let anything: Vec<&Value> = doc["holders"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|h| h["name"] == "anything")
        .collect();
    assert_eq!(anything.len(), 1, "{doc}");
    assert_eq!(anything[0]["most_bytes"], Value::Null);
    assert_eq!(doc["estimate"]["peak_memory_bytes"]["high"], 1_u64 << 30);
}

/// A run is a sequence of stages, and its peak is the largest: the opening of the graph
/// file, the builds of the representations a file lacks, and the kernel's phase. The open
/// file's indexes are held in every stage after the opening. A kept result runs no
/// kernel, so its plan has a bound, and its refusal names its smallest budget.
#[test]
fn the_peak_is_the_largest_stage() {
    let s = small();
    let n = u64::from(s.graph().nodes);
    let at = |g: &GraphFacts, op: &Call, budget| {
        planner::plan(op, g, &machine(), &request(budget, Force::default())).unwrap()
    };
    let names = |p: &Plan| p.stages().iter().map(|s| s.name).collect::<Vec<_>>();
    let spilling = toy::SPILLING.call([]).unwrap();
    let plain = at(&s.graph(), &spilling, PLENTY);
    assert_eq!(names(&plain), ["spilling"]);
    let least = plain.peak_bytes() - plain.reserve();
    // The kernel's phase holds 4 bytes a node of runs at least, 40 at most.
    for (opened, opening_wins) in [(least + 10 * n, false), (least + 100 * n, true)] {
        let g = GraphFacts {
            opened,
            ..s.graph()
        };
        let p = at(&g, &spilling, PLENTY);
        assert_eq!(names(&p), ["opening", "spilling"]);
        let [opening, phase] = p.stages() else {
            unreachable!()
        };
        assert_eq!(opening.holders[0].name, "opening the graph file");
        assert_eq!(
            (p.peak_bytes(), opening.bytes - p.reserve()),
            (opening.bytes, opened)
        );
        assert_eq!(phase.holders[0].name, "graph indexes");
        assert_eq!(phase.bytes, plain.peak_bytes());
        // The high end is the larger stage at its most: the elastic runs at 40 bytes a
        // node pass the opening only in the first case.
        let high = opening.most().max(phase.most());
        assert_eq!(p.high_bytes(), high);
        assert_eq!(high == opening.most(), opening_wins);
    }
    let d = directed(40, 160, 3);
    let g = GraphFacts {
        opened: 1 << 24,
        ..d.graph()
    };
    let p = at(&g, &strong(), 1 << 30);
    assert_eq!(p.stages()[0].name, "opening");
    assert!(p.bounded() && p.fits());
    let kept = GraphFacts {
        kept: true,
        ..d.graph()
    };
    let refused = at(&kept, &strong(), 1);
    assert!(refused.bounded());
    let smallest = refused
        .refusal()
        .unwrap()
        .shortfall
        .as_ref()
        .unwrap()
        .smallest_budget_bytes;
    assert_eq!(smallest, Some(refused.peak_bytes()));
    assert!(at(&kept, &strong(), refused.peak_bytes()).fits());
    // A file without its in-lists builds them, and the projection from them, each in a
    // stage of its own.
    let mut lacking = directed(300, 30_000, 6);
    lacking.inn = None;
    let g = lacking.graph();
    let p = at(&g, &pagerank("full"), PLENTY);
    assert_eq!(names(&p), ["transposing", "pagerank"]);
    let p = at(&g, &kcore(), PLENTY);
    assert_eq!(names(&p), ["transposing", "merging", "kcore"]);
    let merging = &p.stages()[1];
    let held: Vec<&str> = merging.holders.iter().map(|h| h.name).collect();
    assert_eq!(
        held,
        [
            "graph indexes",
            "edges turned around",
            "edges of both directions merged",
            "memory outside the ledger"
        ]
    );
    // The in-lists built first stay through the kernel's phase.
    let holders = |p: &Plan| -> Vec<(&str, Vec<&str>)> {
        p.stages()
            .iter()
            .map(|s| (s.name, s.holders.iter().map(|h| h.name).collect()))
            .collect()
    };
    let p = at(&g, &pagerank("full"), PLENTY);
    assert_eq!(
        holders(&p),
        [
            (
                "transposing",
                vec![
                    "graph indexes",
                    "edges turned around",
                    "memory outside the ledger"
                ]
            ),
            (
                "pagerank",
                vec![
                    "graph indexes",
                    "strengths",
                    "ranks",
                    "partial values",
                    "read buffers",
                    "edges turned around",
                    "memory outside the ledger"
                ]
            ),
        ]
    );
    // A run on the raw copy builds only the copy: a forced raw tier, which cannot read
    // the in-lists, plans no other build.
    let raw = Force {
        tier: Some(Tier::Raw),
        ..Force::default()
    };
    for op in [pagerank("full"), kcore()] {
        let r = planner::plan(&op, &g, &machine(), &request(PLENTY, raw)).unwrap();
        assert_eq!(r.refusal().map(|r| r.error), Some("Unsupported"));
        assert_eq!(names(&r), ["decoding", op.name()]);
    }
    // What the session keeps is checked against the largest stage: the build of the
    // in-lists holds more than pagerank's phase, so a copy that fits beside the phase
    // only is dropped, and the plan fits at its smallest budget.
    let one = Force {
        threads: Some(threads(1)),
        ..Force::default()
    };
    let p = planner::plan(&pagerank("full"), &g, &machine(), &request(PLENTY, one)).unwrap();
    let ledger = |s: &Stage| -> u64 {
        let (_, ledger) = s.holders.split_last().unwrap();
        ledger.iter().map(planner::PlanHolder::planned).sum()
    };
    let [transposing, phase] = p.stages() else {
        unreachable!()
    };
    let (t, k) = (ledger(transposing), ledger(phase));
    assert!(t > k, "{t} {k}");
    let mut kept = request(p.peak_bytes(), one);
    kept.held = vec![planner::Held {
        rep: Representation::Raw,
        bytes: (t - k) / 2,
        usable: true,
    }];
    let p = planner::plan(&pagerank("full"), &g, &machine(), &kept).unwrap();
    assert!(p.fits() && p.drops(Representation::Raw), "{p:?}");
}

/// What every entry declares: a unique name and flag, the name a phase name, parameters
/// that bind at their defaults, at most one edge property, a bound kind for every
/// holder, none without a bound in a stable entry, and a listing. The engine declares
/// every representation it derives, and no other.
#[test]
fn every_entry_declares_what_the_engine_reads() {
    use everygraph_engine::represent::{DERIVED, Derived, derived};
    use everygraph_kernels::operation::{Counts, Needs, Stability, Type};
    // A new representation fails to compile here until it is placed: its place, and
    // whether the engine derives it and keeps it.
    let place = |rep: Representation| match rep {
        Representation::Raw => (0, Some(true)),
        Representation::InLists => (1, Some(true)),
        Representation::Projection => (2, Some(true)),
        Representation::Degrees => (3, Some(false)),
        Representation::Events => (4, None),
        Representation::Property => (5, None),
        Representation::Values => (6, None),
        Representation::EdgeCounts => (7, None),
        Representation::Own(_) => (8, None),
    };
    assert_eq!(Representation::ALL.len(), 8);
    for (i, rep) in Representation::ALL.into_iter().enumerate() {
        let (at, kept) = place(rep);
        assert_eq!(at, i);
        let declared = derived(rep).map(|d| (d.rep, d.kept().is_some()));
        assert_eq!(declared, kept.map(|k| (rep, k)));
    }
    let entries = everygraph_engine::operations();
    let mut names: Vec<_> = entries.iter().map(|e| (e.name, e.flag)).collect();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), entries.len());
    assert!(names.contains(&("pagerank", None)) && names.contains(&("components", Some("strong"))));
    // A flagged entry has a sibling without a flag, whose parameters do not take the
    // flag's name; the listing shows the flag beside the sibling.
    let listed = everygraph_engine::listing();
    for e in entries.iter().filter(|e| e.flag.is_some()) {
        let flag = e.flag.unwrap();
        let sibling = entries
            .iter()
            .find(|s| s.name == e.name && s.flag.is_none());
        let sibling = sibling.unwrap_or_else(|| panic!("{} has no entry without a flag", e.name));
        assert!(
            sibling.params.iter().all(|p| p.name != flag),
            "{} {flag}",
            e.name
        );
        assert!(e.params.iter().all(|p| p.name != flag), "{} {flag}", e.name);
        let item = listed.iter().find(|l| l.entry.name == e.name).unwrap();
        assert!(
            item.flags
                .iter()
                .any(|(f, listed)| *f == flag && std::ptr::eq(listed.entry, *e))
        );
        // A result's key selects its entry again.
        let found = everygraph_engine::operation(e.name, [(flag, "true")]).unwrap();
        assert!(std::ptr::eq(found, *e));
        let found = everygraph_engine::operation(e.name, [(flag, "false")]).unwrap();
        assert!(std::ptr::eq(found, *sibling));
    }
    assert_eq!(
        listed.len(),
        entries.iter().filter(|e| e.flag.is_none()).count()
    );
    for e in &entries {
        assert!(
            (1..=11).contains(&e.name.len()) && e.name.bytes().all(|b| b.is_ascii_lowercase()),
            "{}",
            e.name
        );
        assert!(e.version >= 1 && !e.doc.is_empty());
        let properties = e.params.iter().filter(|p| p.ty == Type::Property).count();
        assert!(properties <= 1, "{}", e.name);
        let variants = e.variants(0);
        assert!(!variants.is_empty(), "{}", e.name);
        for call in variants {
            for (directed, in_lists) in [(false, false), (true, false), (true, true)] {
                let counts = Counts {
                    nodes: 10,
                    entries: 30,
                    max_degree: 5,
                    directed,
                    in_lists,
                    weighted: false,
                    repeats: false,
                    workers: 2,
                };
                let work = call.work(&counts);
                // Its stages: each does something and holds something, and has a name that
                // no other stage of its run has.
                assert!(!work.stages.is_empty(), "{}", e.name);
                let engine = DERIVED.iter().filter_map(Derived::kept).map(|k| k.phase);
                let needs = call.needs(directed).unwrap_or(Needs::OUT);
                let own = needs.declared().iter().map(|d| d.phase);
                let taken = engine.chain(own).chain(["opening", "result"]);
                let mut names: Vec<&str> = taken.collect();
                for s in &work.stages {
                    assert!(!s.holders.is_empty() && !s.step.is_empty(), "{}", e.name);
                    let name = s.name.unwrap_or(e.name);
                    assert!((1..=11).contains(&name.len()), "{} {name}", e.name);
                    assert!(name.bytes().all(|b| b.is_ascii_lowercase()), "{name}");
                    assert!(!names.contains(&name), "{} {name}", e.name);
                    names.push(name);
                }
                // What a stage says it no longer reads, no later stage reads.
                let whole = work.stages.iter().map(|s| s.left_of_own.is_none());
                assert!(whole.is_sorted_by(|a, b| a >= b), "{}", e.name);
                for h in work.holders() {
                    // An exact holder names the reservations it is checked against.
                    assert!(
                        h.most != Some(h.least) || !h.purposes.is_empty(),
                        "{} {}",
                        e.name,
                        h.name
                    );
                    assert!(
                        h.most.is_some() || e.sheet.stability == Stability::Experimental,
                        "{} is stable, and {} has no bound",
                        e.name,
                        h.name
                    );
                }
            }
        }
    }
}

/// Every exact holder of every entry whose state is counted equals the peak of the
/// reservations it names, on directed graphs and the oracle's CI corpus ([`corpus`]); the
/// plan's peak bounds the run's (`check` does that for every choice). The graph of 2^21 sparse
/// identifiers, the one whose triangles are counted by identifier, takes all the operations
/// from `nightly` on, and the triangles alone before.
#[test]
fn exact_holders_equal_what_runs_reserve() {
    use everygraph_kernels::operation::Counts;
    let mut graphs: Vec<(String, Stored)> = vec![
        ("directed".into(), directed(300, 900, 7)),
        (
            "counted".into(),
            Stored::with_counts(&multigraph(200, 700, 5, true), true),
        ),
        ("small".into(), small()),
    ];
    for graph in corpus(1, true) {
        let p = Projection::new(&graph);
        graphs.push((graph.name.clone(), Stored::of(&p)));
    }
    let in_memory = Force {
        tier: Some(Tier::Compressed),
        regime: Some(Regime::InMemory),
        threads: Some(threads(1)),
        ..Force::default()
    };
    let mut checked = 0;
    let mut by_id = Vec::new();
    for (name, s) in &graphs {
        let few = s.nodes() > 1 << 20 && tier() == TestTier::Pr;
        for op in operations(s.nodes()) {
            if op.needs(s.directed).is_err() || few && op.name() != "triangles" {
                continue;
            }
            let g = s.graph();
            let budget = Arc::new(Budget::new(PLENTY));
            let memory = Memory::from(Arc::clone(&budget));
            let (plan, got) = planned_in(s, &op, PLENTY, in_memory, &mut Session::new(), &memory);
            got.unwrap_or_else(|e| panic!("{name} {}: {e}", op.name()));
            if plan.supply(Representation::Projection).is_some() {
                continue;
            }
            let counts = Counts {
                nodes: g.nodes,
                entries: g.entries,
                max_degree: g.max_degree,
                directed: g.directed,
                in_lists: plan.supply(Representation::InLists).is_some(),
                weighted: g.repeats && plan.needs().reads(Representation::Events),
                repeats: g.repeats,
                workers: 1,
            };
            let report = budget.report();
            let made = |purpose| report.purposes.iter().any(|u| u.purpose == purpose);
            if made("triangle counts") && !made("triangle ranks") {
                by_id.push(name);
            }
            for h in op
                .work(&counts)
                .holders()
                .filter(|h| h.most == Some(h.least))
            {
                let reserved: u64 = report
                    .purposes
                    .iter()
                    .filter(|u| h.purposes.contains(&u.purpose))
                    .map(|u| u.peak)
                    .sum();
                assert_eq!(
                    reserved,
                    h.least(&counts),
                    "{name} {} {:?}: {}",
                    op.name(),
                    op.parameters(),
                    h.name
                );
                checked += 1;
            }
        }
    }
    assert!(checked > 10, "{checked}");
    assert_eq!(by_id, ["0288-sparse_ids-u-s400"]);
}

/// What the entries declare of their own representations (`operation::Derived`): one
/// declaration a name, which no representation of the engine has; a phase that no build
/// of the engine and no operation has; the lists of the engine alone to build it from; a
/// build that a plan counts in full, on any graph; and what it holds once built named as
/// a plan's step names it.
#[test]
fn every_representation_an_entry_declares_is_one_and_counted() {
    use everygraph_engine::represent::{self, DERIVED};
    use everygraph_kernels::operation::{Counts, Derived, Needs};
    let counts = |scale: u32| Counts {
        nodes: 1000 * scale,
        entries: 9000 * u64::from(scale),
        max_degree: 900,
        directed: false,
        in_lists: false,
        weighted: false,
        repeats: false,
        workers: 4,
    };
    let says = |d: &Derived| {
        let words = (d.phase, d.step, d.holds, d.reused_by);
        (words, d.needs, [1, 1000].map(|s| (d.work)(&counts(s))))
    };
    let one_a_name = |all: &[&Derived]| {
        all.iter()
            .all(|a| all.iter().all(|b| a.name != b.name || says(a) == says(b)))
    };
    let mut entries = everygraph_engine::operations();
    entries.push(&rating::RATING);
    let mut declared: Vec<&Derived> = Vec::new();
    for call in entries.iter().flat_map(|e| e.variants(0)) {
        let needs = [false, true].map(|directed| call.needs(directed));
        declared.extend(needs.iter().flatten().flat_map(Needs::declared));
    }
    assert!(declared.contains(&&rating::LENGTHS));
    assert!(one_a_name(&declared));
    let other = Derived {
        holds: "something else",
        ..rating::LENGTHS
    };
    assert!(!one_a_name(&[&rating::LENGTHS, &other]));
    for d in declared {
        let name = d.name;
        assert!(DERIVED.iter().all(|e| e.name != name), "{name}");
        assert!((1..=11).contains(&d.phase.len()), "{name}");
        assert!(d.phase.bytes().all(|b| b.is_ascii_lowercase()), "{name}");
        let phases = DERIVED
            .iter()
            .filter_map(represent::Derived::kept)
            .map(|k| k.phase);
        let mut taken = phases.chain(entries.iter().map(|e| e.name));
        assert!(taken.all(|phase| phase != d.phase), "{name}");
        assert!(d.needs.declared().is_empty(), "{name}");
        for rep in Representation::ALL {
            let lists = [Representation::InLists, Representation::Projection];
            let how = d.needs.get(rep);
            let built_from = how == Usage::Needs && lists.contains(&rep);
            assert!(how == Usage::Never || built_from, "{name} {rep:?}");
        }
        let work = (d.work)(&counts(1));
        assert_eq!(work.held.name, d.holds, "{name}");
        for h in work.holders.iter().chain([&work.held]) {
            assert!(h.most.is_some() && h.elastic.is_none(), "{name} {}", h.name);
        }
    }
}

/// The estimate is monotone in the budget: as the budget rises, a plan that
/// fits keeps fitting, its thread count never falls, and every refusal below the
/// smallest budget names the same one.
#[test]
fn the_estimate_is_monotone_in_the_budget() {
    for (name, s) in [
        ("small", small()),
        ("path", path(20_001)),
        ("star", star(20_001)),
        ("directed", directed(300, 900, 8)),
    ] {
        for op in operations(s.nodes()) {
            if op.needs(s.directed).is_err() {
                continue;
            }
            let plan = |b| {
                planner::plan(&op, &s.graph(), &machine(), &request(b, Force::default())).unwrap()
            };
            let smallest = smallest_budget(&s, &op);
            let mut last: Option<Plan> = None;
            for k in 1..=64 {
                let budget = smallest / 2 + smallest * k / 16;
                let p = plan(budget);
                if let Some(before) = &last {
                    let what = format!("{name} {} {:?} at {budget}", op.name(), op.parameters());
                    assert!(!before.fits() || p.fits(), "{what}: fits, then not");
                    assert!(
                        p.threads() >= before.threads() || !before.fits(),
                        "{what}: threads fall"
                    );
                }
                if let Some(r) = p.refusal() {
                    let named = p.bounded().then_some(smallest);
                    assert_eq!(enough(r), named, "{name} {}", op.name());
                }
                assert!(!p.fits() || p.counting_bytes() <= budget);
                last = Some(p);
            }
            assert!(last.unwrap().fits(), "{name} {}", op.name());
        }
    }
}

/// Planted communities: `blocks` blocks of `size` nodes, about `inside` seeded edges a
/// node within its block and one to anywhere, both ways in sorted lists.
fn planted(blocks: u32, size: u32, inside: u32, seed: u64) -> Stored {
    let n = blocks * size;
    let mut x = seed;
    let mut next = |below: u32| {
        x = x
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (x >> 33) as u32 % below
    };
    let mut lists = vec![Vec::new(); n as usize];
    for u in 0..n {
        let block = u / size * size;
        for _ in 0..inside / 2 {
            let v = block + next(size);
            lists[u as usize].push(v);
            lists[v as usize].push(u);
        }
        let v = next(n);
        lists[u as usize].push(v);
        lists[v as usize].push(u);
    }
    let mut offsets = vec![0];
    let mut targets = Vec::new();
    for mut l in lists {
        l.sort_unstable();
        l.dedup();
        targets.extend(l);
        offsets.push(targets.len() as u64);
    }
    Stored::new(offsets, targets, false)
}

/// Leiden's plan counts the quotient graph of every level beyond 0: on planted
/// communities and on a dense random graph, whose quotient graphs hold most of its
/// state, three levels or more each build one; a run in a budget of its plan's peak,
/// at one thread and at four, builds them and is not refused.
#[test]
fn leiden_plans_the_quotient_graph_of_every_level() {
    for s in [planted(64, 40, 12, 3), planted(1, 3000, 60, 5)] {
        leiden_within_its_plan(&s);
    }
}

fn leiden_within_its_plan(s: &Stored) {
    let side = Side::new(s.out.offsets.clone(), s.out.targets.clone());
    let csr = side.csr();
    let options = everygraph_community::Options::default();
    let direct =
        everygraph_community::leiden(&csr, &Memory::unlimited(), Settings::default(), &options)
            .unwrap();
    assert!(direct.levels.len() >= 3, "{} levels", direct.levels.len());
    let communities = call("communities", Vec::new());
    for t in [1, 4] {
        let force = Force {
            threads: Some(threads(t)),
            ..Force::default()
        };
        let peak = planner::plan(
            &communities,
            &s.graph(),
            &machine(),
            &request(PLENTY, force),
        )
        .unwrap()
        .peak_bytes();
        let (plan, got, accountant) =
            planned_budget(s, &communities, peak, force, &mut Session::new());
        assert!(plan.fits(), "{plan:?}");
        got.unwrap_or_else(|e| panic!("{t} threads, budget {peak}: {e}"));
        let quotient = accountant
            .budget
            .report()
            .purposes
            .iter()
            .filter(|u| u.purpose == "quotient graphs")
            .map(|u| u.peak)
            .sum::<u64>();
        assert!(quotient > 0, "{t} threads: no quotient graph built");
    }
}

/// A view never needs more than its parent: no entry's counted work rises when the
/// nodes, the entries or the longest list fall, or when no pair repeats.
#[test]
fn a_view_never_needs_more_than_its_parent() {
    use everygraph_kernels::operation::{Counts, Holder, Stage};
    let parent = Counts {
        nodes: 1 << 20,
        entries: 1 << 24,
        max_degree: 1 << 12,
        directed: false,
        in_lists: false,
        weighted: true,
        repeats: false,
        workers: 8,
    };
    let views = [
        Counts {
            nodes: 1 << 19,
            ..parent
        },
        Counts {
            entries: 1 << 20,
            ..parent
        },
        Counts {
            max_degree: 7,
            ..parent
        },
        Counts {
            weighted: false,
            ..parent
        },
        Counts {
            nodes: 3,
            entries: 5,
            max_degree: 2,
            ..parent
        },
    ];
    for e in everygraph_engine::operations() {
        for call in e.variants(0) {
            let most = |c: &Counts| -> u64 {
                let work = call.work(c);
                let most = |h: &Holder| h.most(c).unwrap_or_else(|| h.least(c));
                let stage = |s: &Stage| s.holders.iter().map(most).sum();
                work.stages.iter().map(stage).max().unwrap()
            };
            for v in &views {
                assert!(
                    most(v) <= most(&parent),
                    "{} {:?}: {v:?}",
                    e.name,
                    call.parameters()
                );
            }
        }
    }
}

/// Leiden runs through its entry as `PageRank` does: the engine's run gives the
/// membership of the community crate's own call, on an undirected graph and on the
/// projection of a directed one, within its plan also with three iterations.
#[test]
fn leiden_runs_through_its_entry() {
    let communities = call("communities", Vec::new());
    for s in [small(), directed(300, 900, 9)] {
        let (plan, got, _) = planned(
            &s,
            &communities,
            PLENTY,
            Force::default(),
            &mut Session::new(),
        );
        let got = got.unwrap();
        let side = match &s.inn {
            Some(inn) => s.projection(inn),
            None => Side::new(s.out.offsets.clone(), s.out.targets.clone()),
        };
        let csr = side.csr();
        let direct = everygraph_community::leiden(
            &csr,
            &Memory::unlimited(),
            Settings::default(),
            &everygraph_community::Options::default(),
        )
        .unwrap();
        let membership: Vec<u64> = direct.membership.iter().map(|&c| u64::from(c)).collect();
        assert_eq!(got[2..], membership[..], "{plan:?}");
        assert!(plan.bounded(), "{plan:?}");
        // A later iteration starts from the communities of the one before, which it
        // holds beside its own.
        let three = call("communities", vec![("iterations", Arg::Count(3))]);
        let (plan, got, peak) = planned(&s, &three, PLENTY, Force::default(), &mut Session::new());
        assert!(
            got.is_ok() && peak + s.graph().held <= plan.peak_bytes(),
            "{plan:?}"
        );
    }
}

/// Every refusal an entry gives for a graph declares a way forward, and the call it names
/// runs on that graph (`docs/ux-contract.md` T-5).
#[test]
fn every_refusal_of_an_entry_has_a_way_forward_that_runs() {
    let mut refused = 0;
    for e in everygraph_engine::operations() {
        for call in e.variants(0) {
            for directed in [false, true] {
                let Err(u) = call.needs(directed) else {
                    continue;
                };
                refused += 1;
                assert!(!u.instead.is_empty() && !u.gives.is_empty(), "{}", e.name);
                let mut given: Vec<(&str, Arg)> = call
                    .args()
                    .iter()
                    .map(|(p, v)| (p.name, v.clone()))
                    .collect();
                given.extend(e.flag.map(|f| (f, Arg::Bool(true))));
                for (name, value) in u.instead {
                    given.retain(|(n, _)| n != name);
                    given.push((name, Arg::from(*value)));
                }
                let other = everygraph_engine::call(e.name, given).unwrap();
                assert!(other.needs(directed).is_ok(), "{} {:?}", e.name, u.instead);
            }
        }
    }
    assert!(
        refused > 0,
        "components(strong=True) refuses an undirected graph"
    );
}

/// The default `PageRank` of Python, which counts the edges of each pair, on a multigraph
/// of more than 2^27 entries runs within the budget its plan names: a segment holds at
/// most 2^27 weights, so they take more than one. The graph is a ring lattice of 8.4 M
/// nodes, each joined to the next eight, with the pair 0–1 twice; 134.4 M entries.
#[test]
#[ignore = "a graph of 134 M entries, about 6 GB: run with --release --ignored"]
fn edge_counted_pagerank_runs_above_2_27_entries() {
    const N: u32 = 8_400_000;
    let mut offsets = Vec::with_capacity(N as usize + 1);
    let mut targets = Vec::with_capacity(16 * N as usize);
    let mut counts = Vec::with_capacity(16 * N as usize);
    offsets.push(0);
    for v in 0..N {
        let mut list: Vec<u32> = (1..=8)
            .flat_map(|k| [(v + k) % N, (v + N - k) % N])
            .collect();
        list.sort_unstable();
        for t in list {
            targets.push(t);
            counts.push(if v.min(t) == 0 && v.max(t) == 1 { 2 } else { 1 });
        }
        offsets.push(targets.len() as u64);
    }
    assert!(targets.len() > 1 << 27);
    let (encoded, bytes) = counted(&offsets, &targets, &counts);
    let out = Side::of(offsets, targets, |_, _| {
        Ok::<_, std::convert::Infallible>(encoded)
    });
    let events = Events::of(bytes, &out.index, &counts);
    drop(counts);
    let s = Stored {
        file: graph_file(&out, None),
        inn: None,
        in_size: None,
        events: [Some(events), None],
        out,
        directed: false,
    };
    let op = call("pagerank", vec![("weight", Arg::Choice("edges"))]);
    let named = planner::plan(
        &op,
        &s.graph(),
        &machine(),
        &request(PLENTY, Force::default()),
    )
    .unwrap()
    .peak_bytes();
    let (plan, got, peak) = planned(&s, &op, named, Force::default(), &mut Session::new());
    assert!(plan.fits(), "{plan:?}");
    let ranks = got.unwrap();
    assert!(peak <= named, "peak {peak} above the plan's {named}");
    let sum: f64 = ranks[2..].iter().map(|&b| f64::from_bits(b)).sum();
    assert!((sum - 1.0).abs() < 1e-9, "{sum}");
}

/// A graph with near the most reduction blocks that its nodes can have: one node in
/// `EVERY` lists all the others of its kind and ends its block at once, and one in 64 of the
/// others is on a ring of eight. Directed, the ring has one way.
fn hubs(directed: bool) -> Stored {
    const NODES: u32 = 40_000;
    const EVERY: u32 = 300;
    let mut lists = vec![Vec::new(); NODES as usize];
    for v in (0..NODES).step_by(EVERY as usize) {
        lists[v as usize].extend((0..NODES).step_by(EVERY as usize).filter(|&u| u != v));
    }
    let ring: Vec<u32> = (0..NODES / 512 * 8).map(|i| i * 64 + 1).collect();
    for ring in ring.chunks(8) {
        for (i, &v) in ring.iter().enumerate() {
            let next = ring[(i + 1) % 8];
            lists[v as usize].push(next);
            if !directed {
                lists[next as usize].push(v);
            }
        }
    }
    let mut offsets = vec![0];
    for list in &mut lists {
        list.sort_unstable();
        list.dedup();
        offsets.push(offsets[offsets.len() - 1] + list.len() as u64);
    }
    Stored::new(offsets, lists.concat(), directed)
}

/// What the drivers hold beside the state of a kernel is the planner's "partial values": on
/// graphs whose sets are cut into many tasks, and on ones of near the most reduction blocks,
/// on 4 threads, the reservations made under it stay within what the plan counts for it, for
/// every entry; so a kernel whose bodies add up more than a sum says so
/// (`operation::Stage::adds`). The tasks a driver over a node set cuts its set into are a
/// holder of the kernel, "node set tasks", in the same way.
#[test]
fn what_the_drivers_hold_is_what_the_plan_counts_for_them() {
    use everygraph_kernels::operation::Counts;
    const TASKS: &str = "node set tasks";
    const STARTS: &str = "edge-map block starts";
    // What a driver reserves for its partial values (`everygraph_kernels::edge_map`), beside
    // the starts of the blocks.
    const PARTIALS: [&str; 4] = [
        "edge-map partial values",
        "edge-map frontier results",
        "edge-map frontier runs",
        "edge-map run ends",
    ];
    let four = Force {
        tier: Some(Tier::Compressed),
        regime: Some(Regime::InMemory),
        threads: Some(threads(4)),
        ..Force::default()
    };
    let (mut tasks, mut wide, mut most_starts) = (0, 0, 0);
    for (name, s) in [
        ("star", star(40_000)),
        ("path", path(40_000)),
        ("directed", directed(30_000, 120_000, 11)),
        ("hubs", hubs(false)),
        ("directed hubs", hubs(true)),
    ] {
        for op in operations(s.nodes()) {
            let budget = Arc::new(Budget::new(PLENTY));
            let memory = Memory::from(Arc::clone(&budget));
            let (plan, got) = planned_in(&s, &op, PLENTY, four, &mut Session::new(), &memory);
            if plan.refusal().is_some() {
                continue;
            }
            let what = format!("{name} {} {:?}", op.name(), op.parameters());
            got.unwrap_or_else(|e| panic!("{what}: {e}"));
            let report = budget.report();
            let peak = |purposes: &[&str]| -> u64 {
                let held = report.purposes.iter();
                held.filter(|u| purposes.contains(&u.purpose))
                    .map(|u| u.peak)
                    .sum()
            };
            let counted = |name| {
                let of = plan.stages().iter().flat_map(|s| &s.holders);
                of.filter(|h| h.name == name).map(PlanHolder::planned).max()
            };
            // The starts of the lists that a run gives its kernel: those of a map of its own
            // are its state.
            let given = 1 + u64::from(plan.supply(Representation::InLists).is_some());
            let starts = peak(&[STARTS]).min(given * 4 * u64::from(blocks(s.nodes()) + 1));
            let drivers = peak(&PARTIALS) + starts;
            for (name, held) in [(TASKS, peak(&[TASKS])), ("partial values", drivers)] {
                if let Some(most) = counted(name) {
                    assert!(
                        held <= most,
                        "{what}: {held} for the {name}, planned {most}"
                    );
                }
            }
            tasks += peak(&[TASKS]);
            // A scan holds a value for each block, and one of the out-lists may run beside one of
            // the in-lists. What a frontier may hold is counted beside them, and has room for a
            // larger value than the entry says.
            let per_block = peak(&PARTIALS[..1]) / u64::from(blocks(s.nodes()));
            let counts = Counts {
                nodes: s.nodes(),
                entries: 0,
                max_degree: 0,
                directed: s.directed,
                in_lists: false,
                weighted: false,
                repeats: false,
                workers: 4,
            };
            let needs = op.needs(s.directed).unwrap();
            let own = needs.declared().iter().map(|d| (d.work)(&counts).adds);
            let stages = op.work(&counts).stages;
            let adds = stages.iter().map(|stage| stage.adds).chain(own).max();
            let adds = given * adds.unwrap();
            assert!(per_block <= adds, "{what}: {per_block} of {adds}");
            wide = wide.max(per_block);
            most_starts = most_starts.max(peak(&[STARTS]));
        }
    }
    assert!(
        tasks > 0 && wide > 8,
        "{tasks} bytes of tasks, {wide} a block"
    );
    let near = u64::from(blocks(40_000)) * 4 * 9 / 10;
    assert!(
        most_starts > near,
        "{most_starts} bytes of starts, {near} wanted"
    );
}

/// Strong components run at the budget that a refusal names, on every tier and regime, on a
/// graph of near the most reduction blocks: their two searches hold a value for each at once.
#[test]
fn strong_components_of_the_most_blocks_run_at_the_budget_named() {
    let s = hubs(true);
    assert_eq!(check_call("hubs", &s, &s, &strong()), 1);
}

/// The listing of the registry says each entry as the interfaces read it
/// (`Listed::to_json`): its name, its parameters with their types and choices, its flags
/// with the entries they select, its columns and its facts, one for one with the entry.
#[test]
fn the_listing_says_every_entry_as_the_interfaces_read_it() {
    use everygraph_kernels::operation::Type;

    let listing = everygraph_engine::listing();
    assert!(!listing.is_empty());
    for listed in &listing {
        let doc = json(&listed.to_json().to_string());
        let entry = listed.entry;
        assert_eq!(doc["name"], entry.name);
        assert_eq!(doc["doc"], entry.doc);
        let params = doc["params"].as_array().unwrap();
        assert_eq!(params.len(), entry.params.len(), "{doc}");
        for (p, listed) in entry.params.iter().zip(params) {
            assert_eq!(listed["name"], p.name, "{doc}");
            let (ty, choices): (&str, &[&str]) = match p.ty {
                Type::Bool => ("bool", &[]),
                Type::Count => ("count", &[]),
                Type::Int => ("int", &[]),
                Type::Real => ("real", &[]),
                Type::Node => ("node", &[]),
                Type::Nodes => ("nodes", &[]),
                Type::Choice(choices) => ("choice", choices),
                Type::Property => ("property", &[]),
            };
            assert_eq!(listed["type"], ty, "{doc}");
            let named: Vec<&str> = listed["choices"]
                .as_array()
                .unwrap()
                .iter()
                .map(|c| c.as_str().unwrap())
                .collect();
            assert_eq!(named, choices, "{doc}");
            assert_eq!(listed["required"], p.default.is_none(), "{doc}");
            assert_eq!(listed["doc"], p.doc, "{doc}");
        }
        let columns: Vec<&str> = doc["columns"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c[0].as_str().unwrap())
            .collect();
        let expected: Vec<&str> = listed.undirected.iter().map(|c| c.name).collect();
        assert_eq!(columns, expected, "{doc}");
        assert_eq!(
            doc["directed_columns"].as_array().unwrap().len(),
            listed.directed.len()
        );
        assert_eq!(doc["facts"].as_array().unwrap().len(), listed.facts.len());
        // A flag selects another entry, listed the same way.
        let flags = doc["flags"].as_array().unwrap();
        assert_eq!(flags.len(), listed.flags.len(), "{doc}");
        for ((name, selected), flag) in listed.flags.iter().zip(flags) {
            assert_eq!(flag[0], *name, "{doc}");
            assert_eq!(flag[1]["name"], selected.entry.name, "{doc}");
        }
    }
}
