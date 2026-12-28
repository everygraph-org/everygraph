use super::*;

// ---- Properties on synthetic counts ---------------------------------------------------

/// What a budget decides of a plan.
type Choice = (
    Option<&'static str>,
    Band,
    NonZeroUsize,
    Regime,
    Tier,
    ReadMode,
    Option<u64>,
);

fn choice(p: &Plan) -> Choice {
    let refusal = p.refusal();
    let named = refusal
        .and_then(|r| r.shortfall.as_ref())
        .and_then(|s| s.smallest_budget_bytes);
    (
        refusal.map(|r| r.error),
        p.band(),
        p.threads(),
        p.regime(),
        p.tier(),
        p.read_mode(),
        named,
    )
}

/// Adds to `found` the budgets on each side of every change of the plan between `low`
/// and `high`, by bisection: a change that two budgets tried do not show is not found.
fn changes(plan: &dyn Fn(u64) -> Plan, low: u64, high: u64, found: &mut Vec<u64>) {
    if choice(&plan(low)) == choice(&plan(high)) {
        return;
    }
    if high - low == 1 {
        found.extend([low, high]);
        return;
    }
    let mid = low + (high - low) / 2;
    changes(plan, low, mid, found);
    changes(plan, mid, high, found);
}

/// What a plan is made on beside the counts of its graph, in units of what the plan
/// holds in the ledger and of the edges: the machine, the session, the other calls of the
/// process, the file and what the caller forces.
#[derive(Clone, Debug)]
struct Site {
    cores: usize,
    cap: Option<usize>,
    force: Force,
    /// Each representation the session keeps: its bytes in units, and whether it is of
    /// this graph.
    held: Vec<(Representation, u64, bool)>,
    /// Units the process's ledger holds for other calls.
    elsewhere: u64,
    /// Units the machine has available and a limit leaves, beside the memory outside the
    /// ledger; `None` on a system that reports no figure.
    memory: Option<(u64, Option<u64>)>,
    /// Of a graph that was written: the 1024ths of its data part that the page cache
    /// holds, where the platform says, and whether a stream can read it direct.
    stored: Option<(Option<u64>, bool)>,
    /// Units the opening of the file held, when the caller counts it.
    opened: u64,
    /// Units the caller takes once the run is done.
    after: u64,
    kept: bool,
}

/// `m` without rounding and on pages of 4 KiB: what a plan says of a budget it names holds
/// on both.
fn on_both_pages(m: &Machine) -> [Machine; 2] {
    [Pages::HEAP, WHOLE_PAGES].map(|pages| Machine {
        pages: pages.rounding(),
        ..*m
    })
}

fn sites() -> impl Strategy<Value = Site> {
    let regime = prop_oneof![
        Just(Regime::InMemory),
        Just(Regime::Mapped),
        Just(Regime::Streamed)
    ];
    let tier = prop_oneof![Just(Tier::Compressed), Just(Tier::Raw)];
    let mode = prop_oneof![Just(ReadMode::Buffered), Just(ReadMode::Direct)];
    let force = (
        prop::option::weighted(0.3, regime),
        prop::option::weighted(0.2, tier),
        prop::option::weighted(0.3, 1..=8_usize),
        prop::option::weighted(0.2, mode),
    )
        .prop_map(|(regime, tier, forced, read_mode)| Force {
            regime,
            tier,
            threads: forced.map(threads),
            read_mode,
            ..Force::default()
        });
    let rep = prop_oneof![
        Just(Representation::Raw),
        Just(Representation::InLists),
        Just(Representation::Projection),
        Just(own::forward()),
        Just(own::LENGTHS)
    ];
    let held = prop::collection::vec((rep, 0..512_u64, prop::bool::weighted(0.8)), 0..3);
    let memory = prop::option::of((0..1024_u64, prop::option::of(0..1024_u64)));
    let stored = prop::option::of((prop::option::of(0..=1024_u64), any::<bool>()));
    (
        (1..=32_usize, prop::option::of(1..=32_usize), force),
        (held, 0..64_u64, memory, stored),
        (
            prop::option::weighted(0.3, 1..512_u64),
            prop::option::weighted(0.3, 1..512_u64),
            prop::bool::weighted(0.1),
        ),
    )
        .prop_map(
            |((cores, cap, force), (held, elsewhere, memory, stored), last)| {
                let (opened, after, kept) = last;
                Site {
                    cores,
                    cap,
                    force,
                    held,
                    elsewhere,
                    memory,
                    stored,
                    opened: opened.unwrap_or(0),
                    after: after.unwrap_or(0),
                    kept,
                }
            },
        )
}

impl Site {
    /// The graph of the counts `g`, the machine and the request without its budget that
    /// this says, when a unit is `unit` bytes and the memory outside the ledger `outside`.
    fn of(&self, g: &GraphFacts, unit: u64, outside: u64) -> (GraphFacts, Machine, Request) {
        let graph = GraphFacts {
            in_memory: self.stored.is_none(),
            stored: self.stored.map(|(cached, direct)| planner::Stored {
                cached: cached.map(|c| g.data_bytes / 1024 * c),
                direct: if direct {
                    Ok(())
                } else {
                    Err(NoDirect::Platform)
                },
            }),
            opened: unit * self.opened,
            kept: self.kept,
            ..g.clone()
        };
        let figures = |(available, left): (u64, Option<u64>)| {
            let left = left.map(|l| outside + unit * l);
            let available = outside + unit * available;
            SystemMemory::new(u64::MAX, available, left.map(|_| u64::MAX), left)
        };
        let machine = Machine {
            cores: threads(self.cores),
            memory: self.memory.map(figures),
            ..machine()
        };
        let mut held: Vec<planner::Held> = Vec::new();
        for &(rep, bytes, usable) in &self.held {
            if held.iter().all(|h| h.rep != rep) {
                held.push(planner::Held {
                    rep,
                    bytes: unit * bytes,
                    usable,
                });
            }
        }
        let request = Request {
            threads: self.cap.map(|t| (threads(t), Origin::Argument)),
            held,
            elsewhere: unit * self.elsewhere,
            after: unit * self.after,
            force: self.force,
            ..Request::default()
        };
        (graph, machine, request)
    }
}

/// The bytes of the columns of the result of `op` on `g`, as its schema declares them.
fn result_bytes(op: &Call, g: &GraphFacts) -> u64 {
    let shape = Shape {
        directed: g.directed,
        in_lists: g.directed && g.inn.is_some(),
    };
    op.result(shape).bytes(g.nodes)
}

/// Sweeps the budget of `op` on `g` and `m`, asked as `ask` says, from 1 byte to well
/// above the budget at which the edges are in memory, across every change of the plan
/// (the budget below it and the budget at it) and a grid between. Checks at each budget:
///
/// - the holders of each stage add up to the stage, at the least, at the most, and as
///   planned with the memory outside the ledger that `everygraph_core::reserve` gives
///   for them; and the largest stage is the plan's peak, in each of the three;
/// - a plan that runs has its peak within the budget, and one admitted to its checkpoint
///   what it holds until there;
/// - the plan is monotone: once admitted it is never refused at more, and its threads never
///   fall as the budget rises. A plan that runs may go to its checkpoint at more, on more
///   threads;
/// - a plan is refused only when what it holds until its checkpoint is above the budget;
/// - what a graph cannot run, neither the budget nor what the session keeps changes;
/// - every refusal of a plan with nothing to count names the same smallest budget S, and S
///   is the smallest budget at which the plan runs: it runs at S and not at S − 1;
/// - a refusal of a plan without a bound names none, and so does one with a count ahead. It
///   offers two: X, the smallest that is admitted; and Y, the smallest at which the run ends
///   whatever it counts;
/// - every budget a refusal offers admits the plan, on the threads it says.
///
/// Returns S, when a refusal named it.
fn sweep(
    op: &Call,
    g: &GraphFacts,
    m: &Machine,
    ask: &Request,
) -> Result<Option<u64>, TestCaseError> {
    let plan = |b: u64| {
        let request = Request {
            memory: Some((b, Origin::Argument)),
            ..ask.clone()
        };
        planner::plan(op, g, m, &request).unwrap()
    };
    // A budget above the machine's memory is a usage error: the sweep stays below.
    let most = m.memory.map_or(u64::MAX, |m| m.total()).min(u64::MAX >> 4);
    let large = plan(most);
    let kept = ask.held.iter().map(|h| h.bytes).sum::<u64>();
    let top = large
        .peak_bytes()
        .saturating_add(g.data_bytes)
        .saturating_add(ask.elsewhere)
        .saturating_add(kept)
        .saturating_mul(2)
        .clamp(2, most);
    let mut budgets: Vec<u64> = (0..=32).map(|i| 1 + top / 32 * i).collect();
    budgets.extend((0..60).map(|i| 1 << i).filter(|b| *b < top));
    changes(&plan, 1, top, &mut budgets);
    let named = plan(1)
        .refusal()
        .and_then(|r| r.shortfall.as_ref())
        .and_then(|s| s.smallest_budget_bytes);
    let offered = |b: u64, kind: WayNote| {
        let ways = plan(b).refusal().map(|r| r.ways_forward.clone());
        let mut ways = ways.unwrap_or_default().into_iter();
        ways.find(|w| w.note == kind).and_then(|w| w.needs_bytes)
    };
    // X is not offered where it is Y but for what its figure rounds away.
    let (x, y) = (
        offered(1, WayNote::AtLeast(None)),
        offered(1, WayNote::Enough(None)),
    );
    prop_assert!(x.is_none() || y.is_some() || x > Some(most));
    let figures = named.into_iter().chain(x).chain(y);
    budgets.extend(figures.flat_map(|s| [s - 1, s, s + 1]));
    budgets.retain(|b| (1..=most).contains(b));
    budgets.sort_unstable();
    budgets.dedup();
    let what = |b: u64| format!("{} {:?} at {b} of {budgets:?}", op.name(), op.parameters());
    // Whether the run of `p` ends when it counts the most that its entry says.
    let ends = |p: &Plan| {
        let holders = p.stages().iter().flat_map(|s| &s.holders);
        let counted = holders.filter(|h| [counting::KEPT, "quotient graphs"].contains(&h.name));
        let most: Vec<(&'static str, Holds)> = counted
            .filter_map(|h| Some((h.name, Holds::exactly(h.most?))))
            .collect();
        p.fits() && p.counted(counting::said(&most)).fits()
    };
    let (mut band, mut on, mut cannot, mut runs) = (Band::Refused, 1, None, None);
    for &b in &budgets {
        let p = plan(b);
        for stage in p.stages() {
            let least: u64 = stage.holders.iter().map(|h| h.least).sum();
            let most: Option<u64> = stage.holders.iter().map(|h| h.most).sum();
            prop_assert_eq!((least, most), (stage.least(), stage.most()));
            prop_assert!(least <= stage.bytes && most.is_none_or(|m| stage.bytes <= m));
            prop_assert!(stage.counting <= stage.bytes);
            let (outside, ledger) = stage.holders.split_last().unwrap();
            let planned: u64 = ledger.iter().map(planner::PlanHolder::planned).sum();
            let beside = reserve(p.threads().get(), p.files(), planned);
            prop_assert_eq!(
                (outside.name, stage.bytes),
                ("memory outside the ledger", planned + beside)
            );
        }
        let stages = p.stages().iter();
        prop_assert_eq!(
            Some(p.least_bytes()),
            stages.clone().map(Stage::least).max()
        );
        prop_assert_eq!(Some(p.peak_bytes()), stages.clone().map(|s| s.bytes).max());
        let high = stages.map(Stage::most).collect::<Option<Vec<u64>>>();
        prop_assert_eq!(p.high_bytes(), high.and_then(|h| h.into_iter().max()));

        let unsupported = p.refusal().is_some_and(|r| r.error != "InsufficientBudget");
        prop_assert_eq!(
            *cannot.get_or_insert(unsupported),
            unsupported,
            "{}",
            what(b)
        );
        if unsupported {
            continue;
        }
        // The reserve counts the file as the run holds it: read through its map, but
        // for the data part that a stream reads by positional reads, through the page
        // cache or direct. A graph that was never written is memory, with no index, and
        // a kept result is served without the data part: the rest of the file, and the
        // index of the result's bytes.
        let rest = FileBytes::mapped(g.bytes - g.data_bytes);
        let files = match p.read_mode() {
            _ if g.in_memory => FileBytes {
                cached: 0,
                ..FileBytes::mapped(g.bytes)
            },
            _ if g.kept => FileBytes {
                cached: rest.cached + result_bytes(op, g),
                ..rest
            },
            ReadMode::Mapped => FileBytes::mapped(g.bytes),
            ReadMode::Buffered => FileBytes {
                cached: g.bytes,
                ..rest
            },
            ReadMode::Direct => rest,
        };
        prop_assert_eq!(p.files(), files, "{}", what(b));
        prop_assert!(p.fits() || band == Band::Refused, "{}: refused", what(b));
        band = p.band();
        match band {
            Band::Run => {
                prop_assert!(p.peak_bytes() <= b, "{}", what(b));
                runs.get_or_insert(b);
            }
            Band::Checkpoint => prop_assert!(p.counting_bytes() <= b, "{}", what(b)),
            Band::Refused => {
                prop_assert!(p.counting_bytes() > b, "{}", what(b));
                let r = p.refusal().unwrap();
                let s = r.shortfall.as_ref().unwrap();
                prop_assert_eq!(
                    s.smallest_budget_bytes.is_some(),
                    p.bounded() && s.at_most_bytes.is_none(),
                    "{}",
                    what(b)
                );
                prop_assert_eq!(s.smallest_budget_bytes, named, "{}", what(b));
                prop_assert_eq!(s.at_most_bytes.is_some(), y.or(x).is_some(), "{}", what(b));
                for way in &r.ways_forward {
                    let Change::Budget {
                        memory: Some(offered),
                        ..
                    } = way.change
                    else {
                        continue;
                    };
                    let admitted = plan(offered);
                    prop_assert!(admitted.fits(), "{}: offered {offered}", what(b));
                    if let WayNote::ForAll(all) = way.note {
                        prop_assert_eq!(admitted.threads().get(), all, "{}", what(b));
                    }
                }
            }
        }
        if let Some(x) = x {
            prop_assert_eq!(p.fits(), b >= x, "{}: admitted from {}", what(b), x);
        }
        if let Some(y) = y {
            // The buffers that read a file's weights are given back before what a run counts
            // is held, which the plan of what it counted knows and Y does not.
            let looser = b < y && op.weight().is_some();
            prop_assert!(
                ends(&p) == (b >= y) || looser,
                "{}: enough from {y}",
                what(b)
            );
        }
        if p.fits() {
            prop_assert!(
                p.threads().get() >= on,
                "{}: threads fell from {on}",
                what(b)
            );
            on = p.threads().get();
        }
    }
    let empty = Request {
        held: Vec::new(),
        ..ask.clone()
    };
    let empty = planner::plan(op, g, m, &empty).unwrap();
    let unsupported = empty.refusal().is_some_and(|r| r.error == "Unsupported");
    prop_assert_eq!(cannot, Some(unsupported), "{} in an empty session", what(0));
    if named.is_some_and(|s| s <= most) {
        prop_assert_eq!(runs, named, "{}: the smallest budget that runs", what(0));
    }
    Ok(named)
}

/// The calls a sweep plans: every call of every entry of the registry, and of the entries
/// declared in the tests: exact holders, upper bounds, a checkpoint, no bound, and a
/// representation of its own.
fn swept(nodes: u32) -> Vec<Call> {
    let declared = [
        &declared::RANKING,
        &declared::JOINING,
        &declared::GROUPING,
        &counting::COUNTING,
        &counting::TALLYING,
        &counting::SPLITTING,
        &counting::GATHERING,
        &rating::RATING,
    ];
    let mut calls = operations(nodes);
    calls.extend(declared.iter().flat_map(|e| e.variants(nodes / 2)));
    calls
}

proptest! {
    #![proptest_config(everygraph_oracle::strategies::config(256))]

    /// The plan on synthetic counts, with no graph, is monotone at every budget and names
    /// the smallest budget that runs ([`sweep`]), on every machine, session and forced
    /// choice of [`sites`].
    #[test]
    fn plans_on_synthetic_counts_are_monotone_and_name_the_smallest_budget_that_runs(
        g in counts(),
        pick in any::<prop::sample::Index>(),
        site in sites(),
    ) {
        let ops = swept(g.nodes);
        let op = &ops[pick.index(ops.len())];
        let alone = planner::plan(op, &g, &machine(), &request(1, Force::default())).unwrap();
        // The memory outside the ledger is most of a small plan: a unit is of what the
        // ledger holds and of the edges, so that the settings are near every threshold.
        let ledger = alone.peak_bytes() - alone.reserve();
        let unit = ledger.saturating_add(g.data_bytes) / 256 + 1;
        let (g, m, ask) = site.of(&g, unit, alone.reserve());
        for m in on_both_pages(&m) {
            let named = sweep(op, &g, &m, &ask)?;
            // The smallest budget is the smallest over every thread count the call may take:
            // each count, forced, names its own.
            if let (Some(named), None) = (named, ask.force.threads) {
                let on = |t: usize, budget: u64| {
                    let force = Force { threads: Some(threads(t)), ..ask.force };
                    let request = Request {
                        memory: Some((budget, Origin::Argument)),
                        force,
                        ..ask.clone()
                    };
                    planner::plan(op, &g, &m, &request).unwrap()
                };
                let most = on(1, u64::MAX >> 4).threads().max(alone.threads()).get();
                let most = most.max(ask.threads.map_or(m.cores.get(), |(cap, _)| cap.get()));
                let least = (1..=most).filter_map(|t| {
                    let refused = on(t, 1);
                    refused.refusal()?.shortfall.as_ref()?.smallest_budget_bytes
                });
                prop_assert_eq!(least.min(), Some(named), "{}", op.name());
            }
        }
    }
}

proptest! {
    #![proptest_config(everygraph_oracle::strategies::config(256))]

    /// The unforced plan runs wherever the forced-compressed plan runs, on the sites of
    /// [`sites`] with a usable raw copy of any size in every session: at a grid of budgets
    /// and on each side of every change of the forced plan.
    #[test]
    fn the_unforced_plan_runs_wherever_the_forced_compressed_plan_runs(
        g in counts(),
        pick in any::<prop::sample::Index>(),
        site in sites(),
        copy in 0..512_u64,
    ) {
        let ops = swept(g.nodes);
        let op = &ops[pick.index(ops.len())];
        let alone = planner::plan(op, &g, &machine(), &request(1, Force::default())).unwrap();
        let ledger = alone.peak_bytes() - alone.reserve();
        let unit = ledger.saturating_add(g.data_bytes) / 256 + 1;
        let mut site = site;
        site.held.retain(|h| h.0 != Representation::Raw);
        site.held.insert(0, (Representation::Raw, copy, true));
        let (g, m, ask) = site.of(&g, unit, alone.reserve());
        let plan = |tier, b| {
            let request = Request {
                memory: Some((b, Origin::Argument)),
                force: Force { tier, ..ask.force },
                ..ask.clone()
            };
            planner::plan(op, &g, &m, &request).unwrap()
        };
        let most = m.memory.map_or(u64::MAX, |m| m.total()).min(u64::MAX >> 4);
        let top = plan(Some(Tier::Compressed), most).peak_bytes().saturating_mul(2).clamp(2, most);
        let mut budgets: Vec<u64> = (0..=32).map(|i| 1 + top / 32 * i).collect();
        changes(&|b| plan(Some(Tier::Compressed), b), 1, top, &mut budgets);
        for b in budgets.into_iter().filter(|b| (1..=most).contains(b)) {
            if plan(Some(Tier::Compressed), b).band() == Band::Run {
                prop_assert_eq!(plan(None, b).band(), Band::Run, "{} at {}", op.name(), b);
            }
        }
    }
}

/// The sweep on the two cases that failed it, each a search in a session that keeps a raw
/// copy smaller than the readers' buffers. The refusal named the budget of the plan on
/// the compressed lists, though the plan on the copy runs in less. And with rows that the
/// caller takes after the run, the copy was chosen where its stage after the run did not
/// fit: the plan ran at a budget and was refused at a larger one.
#[test]
fn the_sweep_holds_on_the_cases_that_failed_it() {
    let copy = |bytes| {
        vec![planner::Held {
            rep: Representation::Raw,
            bytes,
            usable: true,
        }]
    };
    let small = counted_graph(150, 5000, 100, false, false);
    let ask = Request {
        held: copy(48_000),
        ..Request::default()
    };
    for m in on_both_pages(&machine()) {
        let named = sweep(&search(75, None, "out"), &small, &m, &ask).unwrap();
        assert!(named.is_some());
    }
    let dense = counted_graph(1859, 1_702_524, 916, false, false);
    let one = Machine {
        cores: threads(1),
        ..machine()
    };
    let ask = Request {
        held: copy(0),
        after: 424_000,
        ..Request::default()
    };
    for m in on_both_pages(&one) {
        let named = sweep(&search(929, None, "out"), &dense, &m, &ask).unwrap();
        assert!(named.is_some());
    }
}

/// What the session keeps does not decide whether a call can run ([`sweep`]). The forward
/// lists of a directed graph leave triangles no list to read, and it is refused on the raw
/// copy and as a stream all the same. In-lists that a session keeps have no events, so a
/// ranking that weighs those of a file without in-lists is refused beside them too.
#[test]
fn what_a_session_keeps_does_not_decide_whether_a_call_can_run() {
    let triangles = call("triangles", Vec::new());
    let weighted = call("pagerank", vec![("weight", Arg::Choice("edges"))]);
    let forced = [
        (Some(Tier::Raw), None),
        (None, Some(Regime::Streamed)),
        (None, None),
    ];
    for in_lists in [false, true] {
        let g = GraphFacts {
            repeats: true,
            ..counted_graph(100_000, 1_000_000, 1000, true, in_lists)
        };
        for (op, rep) in [
            (&triangles, own::forward()),
            (&weighted, Representation::InLists),
        ] {
            for ((tier, regime), bytes) in forced.into_iter().zip([0, 6_000_000, 60_000_000]) {
                let ask = Request {
                    held: vec![planner::Held {
                        rep,
                        bytes,
                        usable: true,
                    }],
                    force: Force {
                        tier,
                        regime,
                        ..Force::default()
                    },
                    ..Request::default()
                };
                for m in on_both_pages(&machine()) {
                    let runs = sweep(op, &g, &m, &ask).unwrap().is_some();
                    let free = (tier, regime) == (None, None);
                    let weighs = op.name() == "pagerank" && !in_lists;
                    assert_eq!(runs, free && !weighs, "{} {ask:?}", op.name());
                }
            }
        }
    }
}

/// `PageRank` on a graph of Friendster's counts (65.6 M nodes, 1.8 G edges, both
/// directions stored) at 2 GiB: its refusal names the smallest budget, at which the plan
/// runs, on a system that reports its memory and on one that reports none. (The
/// validation matrix once recorded `smallest_budget_bytes: null` for this cell.)
#[test]
fn pagerank_on_friendsters_counts_names_its_smallest_budget() {
    let friendster = GraphFacts {
        stored: Some(planner::Stored {
            cached: Some(0),
            direct: Ok(()),
        }),
        ..counted_graph(65_608_366, 3_612_134_270, 5214, false, false)
    };
    let figures = SystemMemory::new(64 << 30, 48 << 30, None, None);
    for memory in [None, Some(figures)] {
        let m = Machine {
            memory,
            ..machine()
        };
        let op = pagerank("full");
        for m in on_both_pages(&m) {
            let named = sweep(&op, &friendster, &m, &Request::default()).unwrap();
            let refused = planner::plan(&op, &friendster, &m, &request(2 << 30, Force::default()));
            let refused = refused.unwrap();
            let shortfall = refused.refusal().unwrap().shortfall.as_ref().unwrap();
            assert!(named.is_some_and(|s| s > 2 << 30), "{named:?}");
            assert_eq!(shortfall.smallest_budget_bytes, named);
        }
    }
}

proptest! {
    #![proptest_config(everygraph_oracle::strategies::config(128))]

    /// The obvious choice (ADR 0031, step 2) on synthetic counts and machine figures. A
    /// plan that fits is in memory exactly when its holders fit and its data part S is in
    /// memory: a graph never written, or S ≤ M, where M = min(machine available, limit
    /// available) − the ledger's use elsewhere − the peak of the in-memory plan that needs
    /// least (one that keeps what its entry declares needs more); each figure
    /// counts the cached bytes once, so what the page cache holds does not decide alone.
    /// A streamed plan reads direct exactly when M beside the stream that reads through
    /// the page cache is less than S and the page cache does not hold S, or the budget
    /// does not hold that stream. The thread count of a plan that fits never falls as the
    /// budget rises, so the switch to in memory keeps it.
    #[test]
    fn the_obvious_choice_follows_the_page_cache_beside_the_run(
        g in counts(),
        pick in any::<prop::sample::Index>(),
        steps in prop::collection::vec(0..4096_u64, 1..12),
        figures in (0..4096_u64, prop::option::of(0..4096_u64), 0..=1024_u64, 0..64_u64),
        written in any::<bool>(),
    ) {
        let ops = operations(g.nodes);
        let op = &ops[pick.index(ops.len())];
        let (available, left, share, elsewhere) = figures;
        let unknown = planner::plan(op, &g, &machine(), &request(1, Force::default())).unwrap();
        let scale = unknown.peak_bytes().max(1);
        let unit = scale.saturating_add(g.data_bytes) / 2048;
        let cached = g.data_bytes / 1024 * share;
        let g = GraphFacts {
            in_memory: !written,
            stored: written.then_some(planner::Stored { cached: Some(cached), direct: Ok(()) }),
            ..g
        };
        let left = left.map(|l| unit * l);
        let memory = SystemMemory::new(u64::MAX, unit * available, left.map(|_| u64::MAX), left);
        let m = Machine { memory: Some(memory), ..machine() };
        let elsewhere = unit * elsewhere;
        let free = |peak: u64| {
            let room = left.map_or(memory.machine_available, |l| memory.machine_available.min(l));
            room.saturating_sub(elsewhere.saturating_add(peak))
        };
        let plan = |b, force| {
            let request = Request { elsewhere, ..request(b, force) };
            planner::plan(op, &g, &m, &request).unwrap()
        };
        let mut budgets: Vec<u64> = steps.iter().map(|x| scale / 1024 * x + 1).collect();
        budgets.sort_unstable();
        let mut threads = NonZeroUsize::MIN;
        for b in budgets {
            let p = plan(b, Force::default());
            if !p.fits() {
                continue;
            }
            prop_assert!(p.threads() >= threads, "{} at {b}: threads fell", op.name());
            threads = p.threads();
            if p.kept() || p.tier() != Tier::Compressed {
                continue;
            }
            prop_assert!(p.counting_bytes() <= b);
            let data = json(&p.to_json())["regime"]["working_bytes"].as_u64().unwrap();
            let held = Force {
                regime: Some(Regime::InMemory),
                threads: Some(p.threads()),
                ..Force::default()
            };
            let held = plan(1, held).peak_bytes();
            let resident = !written || data <= free(held);
            prop_assert_eq!(
                p.regime() == Regime::InMemory,
                resident && held <= b,
                "{} at {}: {:?}", op.name(), b, p
            );
            if p.regime() == Regime::Streamed {
                let buffered = Force {
                    regime: Some(Regime::Streamed),
                    read_mode: Some(ReadMode::Buffered),
                    threads: Some(p.threads()),
                    ..Force::default()
                };
                let buffered = plan(b, buffered).peak_bytes();
                let direct = (free(buffered) < data && cached < data) || buffered > b;
                prop_assert_eq!(p.read_mode() == ReadMode::Direct, direct, "{:?}", p);
            }
        }
    }
}

proptest! {
    #![proptest_config(everygraph_oracle::strategies::config(128))]

    /// The default budget (P-11) on synthetic counts and machine figures. With figures it
    /// is the rule of `SystemMemory::default_budget` on the threads the plan would take
    /// with no limit. With none it is the smallest budget that fits on those threads
    /// through the page cache: the plan fits wherever the plan with no limit does and keeps
    /// its threads, a byte less does not fit on them so, a written graph with edges is
    /// never planned in memory, and
    /// a graph never written is. It is the peak of the plan with no limit, or less where
    /// a scan's stream, which does not read the data part through the map, needs less, and
    /// where a run frees what its entry declares once it has read it.
    #[test]
    fn the_default_budget_follows_the_figures_or_is_the_smallest_that_fits(
        g in counts(),
        pick in any::<prop::sample::Index>(),
        figures in (1..=u64::MAX, any::<u64>(), prop::option::of(any::<u64>()), any::<u64>()),
        commit in prop::option::of(any::<u64>()),
        written in any::<bool>(),
        elsewhere in 0..=1_u64 << 40,
    ) {
        let ops = operations(g.nodes);
        let op = &ops[pick.index(ops.len())];
        let g = GraphFacts {
            in_memory: !written,
            stored: written.then_some(planner::Stored { cached: Some(0), direct: Ok(()) }),
            ..g
        };
        let plan = |m: &Machine, memory: Option<u64>, force| {
            let request = Request {
                memory: memory.map(|b| (b, Origin::Argument)),
                elsewhere,
                force,
                ..Request::default()
            };
            planner::plan(op, &g, m, &request).unwrap()
        };
        let unlimited = plan(&machine(), Some(u64::MAX), Force::default());
        let first = unlimited.threads();

        let (total, available, limit, left) = figures;
        let memory = SystemMemory::new(total, available % total, limit, limit.map(|l| left % l.max(1)));
        let memory = commit.map_or(memory, |c| memory.with_commit(c));
        let known = Machine { memory: Some(memory), ..machine() };
        let p = plan(&known, None, Force::default());
        prop_assert_eq!(p.budget(), memory.default_budget(first.get()), "{:?}", memory);
        prop_assert!(p.budget() <= memory.available());
        prop_assert!(p.threads() <= first);

        let p = plan(&machine(), None, Force::default());
        prop_assert!(p.budget() <= unlimited.peak_bytes(), "{:?}", p);
        prop_assert_eq!(p.threads(), first, "{:?}", p);
        prop_assert_eq!(p.fits(), unlimited.fits(), "{:?}", p);
        if p.fits() {
            prop_assert_eq!(p.peak_bytes(), p.budget(), "{:?}", p);
            let frees = p.needs().declared().iter().any(|&d| {
                p.supply(Representation::Own(d)) == Some(planner::Supply::Alone)
            });
            if p.regime() != Regime::Streamed && !frees {
                prop_assert_eq!(p.budget(), unlimited.peak_bytes(), "{:?}", p);
            }
            let fixed = Force {
                threads: Some(first),
                read_mode: Some(ReadMode::Buffered),
                ..Force::default()
            };
            let below = plan(&machine(), Some(p.budget() - 1), fixed);
            prop_assert!(below.band() != Band::Run, "{} fits a byte below its default: {:?}", op.name(), below);
            let data = json(&p.to_json())["regime"]["working_bytes"].as_u64().unwrap();
            if !p.kept() && p.tier() == Tier::Compressed {
                prop_assert_eq!(p.regime() == Regime::InMemory, !written || data == 0, "{:?}", p);
            }
        }
    }
}

/// Checks that no figure of a plan on `large` saturates: each plan's least, peak and
/// high are far below 2^64, and above those of `half`, a graph of half the counts.
fn no_figure_saturates(large: &GraphFacts, half: &GraphFacts) {
    for op in operations(u32::MAX) {
        let plan = |g: &GraphFacts| {
            planner::plan(&op, g, &machine(), &request(1, Force::default())).unwrap()
        };
        let (p, q) = (plan(large), plan(half));
        let directed = large.directed;
        let what = format!("{} {:?} directed {directed}", op.name(), op.parameters());
        assert_eq!(p.bounded(), q.bounded(), "{what}");
        let highs = p.high_bytes().zip(q.high_bytes());
        let pairs = [
            (p.least_bytes(), q.least_bytes()),
            (p.peak_bytes(), q.peak_bytes()),
        ];
        for (a, b) in pairs.into_iter().chain(highs) {
            assert!(a < 1 << 60 && a > b, "{what}: {a} against {b}");
        }
    }
}

/// No figure saturates at 2^32 − 1 nodes and 2^40 entries.
#[test]
fn plans_do_not_saturate_at_the_largest_counts() {
    for directed in [false, true] {
        let large = counted_graph(u32::MAX, 1 << 40, u32::MAX, directed, true);
        let half = counted_graph(u32::MAX / 2, 1 << 39, u32::MAX / 2, directed, true);
        no_figure_saturates(&large, &half);
    }
}

/// A plan counts sizes, the same on every target: no figure saturates where the index
/// of the in-lists to build has a part whose bit positions a 32-bit `usize` cannot
/// count. With 2^29 − 1 nodes and 2^35 entries their records take about 272 bytes a node
/// (`in_lists_bound`), so each byte offset keeps 8 low bits: a low part of 2^32 bits.
#[test]
fn plans_count_an_index_too_long_for_a_32_bit_target() {
    for directed in [false, true] {
        let large = counted_graph((1 << 29) - 1, 1 << 35, 1 << 20, directed, false);
        let half = counted_graph((1 << 28) - 1, 1 << 34, 1 << 19, directed, false);
        no_figure_saturates(&large, &half);
    }
}

/// A plan that fits on no thread count is shown on the threads the call takes, whatever
/// refuses it: its figures are those of the plan forced on them, for a call the graph
/// cannot run as for one its budget refuses. So a target that cannot run a call (a
/// 32-bit one, past one segment of per-node state) shows the figures of one that can.
#[test]
fn a_refused_plan_is_shown_on_the_threads_the_call_takes() {
    let mut cannot = 0;
    for directed in [false, true] {
        let g = counted_graph(1 << 20, 1 << 26, 1 << 12, directed, false);
        for op in operations(g.nodes) {
            let plan = |budget, force| planner::plan(&op, &g, &machine(), &request(budget, force));
            let unlimited = plan(u64::MAX, Force::default()).unwrap();
            let on = Force {
                threads: Some(unlimited.threads()),
                ..Force::default()
            };
            let (p, forced) = (plan(1, Force::default()).unwrap(), plan(1, on).unwrap());
            let what = format!("{} {:?} directed {directed}", op.name(), op.parameters());
            assert!(unlimited.threads().get() > 1, "{what}");
            assert_eq!(
                p.refusal().map(|r| r.error),
                forced.refusal().map(|r| r.error),
                "{what}"
            );
            assert_eq!(p.threads(), forced.threads(), "{what}");
            assert_eq!(p.peak_bytes(), forced.peak_bytes(), "{what}");
            cannot += usize::from(p.refusal().is_some_and(|r| r.error == "Unsupported"));
        }
    }
    assert!(cannot > 0);
}
