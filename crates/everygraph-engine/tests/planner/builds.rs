use super::*;

// ---- Builds -------------------------------------------------------------------------

/// The threads of machine `m`, forced: the tests that sweep a build's budgets keep its
/// threads, which otherwise fall where its plan does not fit on them all
/// (`a_build_refused_before_any_work_offers_one_thread_its_threads_or_a_machine`).
fn forced(m: &Machine) -> Force {
    Force {
        threads: Some(m.cores),
        ..Force::default()
    }
}

/// Where a build runs: its threads, and whether its arrays hold whole pages, as those of
/// the page backend of a native build do, or their sizes. What a refusal names holds on
/// both.
#[derive(Clone, Copy, Debug)]
struct Host {
    cores: usize,
    paged: bool,
}

impl From<usize> for Host {
    fn from(cores: usize) -> Self {
        Self {
            cores,
            paged: false,
        }
    }
}

impl Host {
    /// `cores` threads without and with pages.
    fn both(cores: usize) -> [Self; 2] {
        [false, true].map(|paged| Self { cores, paged })
    }

    fn on_one(self) -> Self {
        Self { cores: 1, ..self }
    }

    fn pages(self) -> Pages {
        fn rounding() -> Rounding {
            Rounding {
                from: 128 << 10,
                page: 4 << 10,
            }
        }
        if self.paged {
            Pages::HEAP.with_rounding(rounding)
        } else {
            Pages::HEAP
        }
    }

    fn machine(self) -> Machine {
        Machine {
            cores: threads(self.cores),
            pages: self.pages().rounding(),
            ..machine()
        }
    }
}

/// The input of a build of `rows` random rows of `nodes` identifiers, read in blocks of
/// `block` bytes, and its text.
fn build_input(rows: u64, nodes: u64, block: usize, directed: bool) -> (Vec<u8>, BuildInput) {
    build_keys(rows, nodes, block, directed, false)
}

/// How the identifiers of an input are named.
#[derive(Clone, Copy, Debug)]
pub(super) enum Names {
    /// Integers from `from`: from 0, far from it, or at or above 2^32.
    Integers { from: u64 },
    /// Integers from 0, and a last row whose source is 5,000,000,000: the bitmap of
    /// integer identifiers is tried, then given up for the hashed form.
    Tail,
    /// Integers from 0, `step` apart: the bitmap of integer identifiers holds them in
    /// arrays or in bitmaps, a first block does not show how many, and the dense rule
    /// keeps it or not; or it ends where they pass its limit.
    Spread { step: u64 },
    /// Text, `n<i>`; with `long` above 0, the first `long` rows name their ends
    /// `l<pad><i>`, `pad` bytes longer, which come first in the identifiers' order.
    Text { long: u64, pad: usize },
}

impl Names {
    pub(super) const INTEGERS: Self = Self::Integers { from: 0 };
    pub(super) const TEXT: Self = Self::Text { long: 0, pad: 0 };
}

/// What an input stores beside its pairs, and how its rows fall.
#[derive(Clone, Copy, Debug)]
pub(super) struct InputShape {
    /// A weight and a time column, named in a header.
    weight: bool,
    time: bool,
    duplicates: everygraph_ingest::build::Duplicates,
    /// The rows start at one of 8 nodes, whose out-lists are long; or end at node 0,
    /// whose in-list is long.
    hubs: Option<Hubs>,
}

impl InputShape {
    /// Pairs alone, from random rows.
    pub(super) const PLAIN: Self = Self {
        weight: false,
        time: false,
        duplicates: everygraph_ingest::build::Duplicates::Events,
        hubs: None,
    };
}

/// Which lists of the 8 hubs of an input are long.
#[derive(Clone, Copy, Debug)]
enum Hubs {
    Out,
    In,
}

/// How the text of an input is read: a header, when it starts with one, names the
/// weight and time columns read.
fn text_options(text: &[u8]) -> everygraph_ingest::text::TextOptions {
    use everygraph_ingest::text::{Header, TextOptions};
    let header = text.split(|&b| b == b'\n').next().unwrap_or_default();
    if !header.starts_with(b"source ") {
        return TextOptions::default();
    }
    let named = |name: &str| {
        let mut fields = header.split(|&b| b == b' ');
        fields.any(|f| f == name.as_bytes()).then(|| name.into())
    };
    TextOptions {
        header: Header::Present,
        weight: named("weight"),
        time: named("time"),
        ..TextOptions::default()
    }
}

/// A build's input: `rows` random rows over `nodes` identifiers named as `names` says,
/// as `shape` says, read in blocks of `block` bytes, built on `cores` threads.
#[derive(Clone, Copy, Debug)]
pub(super) struct Case {
    pub(super) rows: u64,
    pub(super) nodes: u64,
    pub(super) block: usize,
    pub(super) directed: bool,
    pub(super) in_adjacency: bool,
    pub(super) names: Names,
    pub(super) shape: InputShape,
    pub(super) cores: usize,
}

impl Case {
    /// The text and the input the planner reads.
    pub(super) fn input(&self) -> (Vec<u8>, BuildInput) {
        use everygraph_ingest::build::{BuildOptions, GraphOptions};
        use everygraph_ingest::ids::KeyKind;
        let shape = self.shape;
        let mut state = self.rows ^ self.nodes;
        let mut next = || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            (state >> 33) % self.nodes
        };
        // The weight and the time of row `row`, and the end of its line.
        let columns = |row: u64| {
            let mut line = String::new();
            if shape.weight {
                line += &format!(" {}", (row % 64) as f64 / 16.0);
            }
            if shape.time {
                line += &format!(" {}", row % 1_000);
            }
            line + "\n"
        };
        let mut text = Vec::new();
        if shape.weight || shape.time {
            text.extend_from_slice(b"source target");
            if shape.weight {
                text.extend_from_slice(b" weight");
            }
            if shape.time {
                text.extend_from_slice(b" time");
            }
            text.push(b'\n');
        }
        for row in 0..self.rows {
            let (s, t) = match (next(), next(), shape.hubs) {
                (s, t, Some(Hubs::Out)) => (s % 8, t),
                (s, _, Some(Hubs::In)) => (s, 0),
                (s, t, None) => (s, t),
            };
            let line = match self.names {
                Names::Integers { from } => format!("{} {}", from + s, from + t),
                Names::Tail => format!("{s} {t}"),
                Names::Spread { step } => format!("{} {}", s * step, t * step),
                Names::Text { long, pad } if row < long => {
                    let pad = "x".repeat(pad);
                    format!("l{pad}{s} l{pad}{t}")
                }
                Names::Text { .. } => format!("n{s} n{t}"),
            };
            text.extend_from_slice((line + &columns(row)).as_bytes());
        }
        if matches!(self.names, Names::Tail) {
            let line = format!("5000000000 1{}", columns(self.rows));
            text.extend_from_slice(line.as_bytes());
        }
        let graph = GraphOptions {
            directed: self.directed,
            duplicates: shape.duplicates,
            ..GraphOptions::default()
        };
        let mut options = BuildOptions::new(graph, threads(1));
        options.in_adjacency = self.in_adjacency;
        if matches!(self.names, Names::Text { .. }) {
            options.ids = options.ids.with_kind(KeyKind::Bytes);
        }
        let input = input_of(&text, self.block, options);
        (text, input)
    }
}

/// The input the planner reads of `text`, read in blocks of `block` bytes, built with
/// `options`.
fn input_of(
    text: &[u8],
    block: usize,
    options: everygraph_ingest::build::BuildOptions,
) -> BuildInput {
    use everygraph_ingest::build::Sample;
    use everygraph_ingest::hooks::open_with_chunk;
    let reader = open_with_chunk(MemorySource::new(text), &text_options(text), block).unwrap();
    BuildInput {
        sample: Sample::within(&reader, &Memory::unlimited())
            .unwrap()
            .unwrap(),
        options,
    }
}

/// How the identifiers of a random input are named: integers from 0, from far above it
/// or from at or above 2^32, with a last one at 5,000,000,000, or spread 2 to 5,000
/// apart; text, with long names first.
fn names() -> impl Strategy<Value = Names> {
    prop_oneof![
        3 => Just(Names::INTEGERS),
        1 => (1_u64 << 30..1 << 40).prop_map(|from| Names::Integers { from }),
        1 => Just(Names::Tail),
        2 => prop_oneof![2_u64..64, 64_u64..5_000].prop_map(|step| Names::Spread { step }),
        3 => Just(Names::TEXT),
        1 => (1_u64..5_000, 50_usize..600).prop_map(|(long, pad)| Names::Text { long, pad }),
    ]
}

/// The shapes of random inputs: no column, a weight, a time or both, under each
/// `duplicates` option; rows from 8 hubs one time in three, and into one one time in
/// three.
fn shapes() -> impl Strategy<Value = InputShape> {
    use everygraph_ingest::build::Duplicates;
    let duplicates = prop_oneof![
        Just(Duplicates::Events),
        Just(Duplicates::Sum),
        Just(Duplicates::Collapse)
    ];
    let hubs = prop_oneof![Just(None), Just(Some(Hubs::Out)), Just(Some(Hubs::In))];
    (any::<(bool, bool)>(), duplicates, hubs).prop_map(|((weight, time), duplicates, hubs)| {
        InputShape {
            weight,
            time,
            duplicates,
            hubs,
        }
    })
}

/// Random inputs: up to 20,000 rows, 40,000 to 300,000 or 1,000,000 to 2,500,000, each in
/// blocks of up to 64 KiB, of up to 4 MiB, or of 4 to 24 MiB, which a few threads read
/// 20 MiB or more at once; over up to
/// 300,000 identifiers named as [`names`] says, shaped as [`shapes`] says, directed with
/// and without the in-adjacency, on 1 to 8 threads. Rows into one identifier come by the
/// 100,000 at least, with the in-adjacency that holds them: the transposition's cut
/// binds.
fn inputs() -> impl Strategy<Value = Case> {
    (
        (
            prop_oneof![
                6 => 1_u64..20_000,
                2 => 40_000_u64..300_000,
                1 => 1_000_000_u64..2_500_000,
            ],
            prop_oneof![
                6 => 4_096_usize..65_536,
                2 => 65_536_usize..(4 << 20),
                1 => (4_usize << 20)..(24 << 20),
            ],
        ),
        1_u64..300_000,
        (any::<bool>(), any::<bool>()),
        names(),
        shapes(),
        1_usize..9,
    )
        .prop_map(
            |((rows, block), nodes, (directed, in_adjacency), names, shape, cores)| {
                let (rows, directed, in_adjacency) = match shape.hubs {
                    Some(Hubs::In) => (rows.max(100_000 + rows % 200_000), true, true),
                    _ => (rows, directed, in_adjacency),
                };
                Case {
                    rows,
                    nodes,
                    block,
                    directed,
                    in_adjacency,
                    names,
                    shape,
                    cores,
                }
            },
        )
}

/// `text` with `rows` rows at its end to the first `hubs` identifiers in turn, each from
/// the identifiers after them in order (named as [`Names::TEXT`] or integers): their lists
/// are the longest, and are in no block of `text`, so that only the cut knows what the
/// build holds to finish them.
fn with_late_hubs(mut text: Vec<u8>, hubs: u64, rows: u64, text_keys: bool) -> Vec<u8> {
    let name = if text_keys { "n" } else { "" };
    for i in 0..rows {
        let (hub, other) = (i % hubs, hubs + i / hubs);
        text.extend_from_slice(format!("{name}{other} {name}{hub}\n").as_bytes());
    }
    text
}

/// How a build ends, run as the command line runs it: planned, admitted into a process
/// ledger of its budget, and decided at its checkpoints.
#[derive(Debug, PartialEq, Eq)]
enum Built {
    /// It completed, with the graph's bytes.
    Done(Vec<u8>),
    /// Refused before any work.
    Before,
    /// Refused at a checkpoint: once its identifiers are read, its cut, or the
    /// transposition's.
    AtCut(Named),
    /// A reservation was refused before the cut.
    Failed(String),
    /// A reservation was refused past the cut.
    Past(String),
}

/// What a refusal at a checkpoint names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Named {
    /// Whether the build was refused once its identifiers were read, naming the least
    /// that reaches its cut.
    identifiers: bool,
    /// The budget it names on the build's threads.
    needs: u64,
    /// Whether that budget is the exact smallest (`smallest_budget_bytes`).
    exact: bool,
    /// The budget it names on one thread, when it names one apart.
    one: Option<u64>,
    /// What it says of that budget.
    one_note: Option<planner::WayNote>,
    /// Whether the build was planned again with what holds whatever its identifiers, its
    /// dictionary having failed on its budget ([`gated_replanning`]).
    replanned: bool,
}

/// The checkpoint that refused a build.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum At {
    /// Once its identifiers are read: it names a budget that reaches its cut.
    Identifiers,
    /// Once its dictionary failed on its budget, the identifiers read: planned again with
    /// what holds whatever they are. Identifiers chosen against the hash end here, and
    /// others only where they fall beyond a bound of the plan.
    Replanned,
    /// Its cut, or the transposition's.
    Cut,
}

impl Named {
    /// The checkpoint that made this refusal.
    fn at(&self) -> At {
        match (self.replanned, self.identifiers) {
            (true, _) => At::Replanned,
            (false, true) => At::Identifiers,
            (false, false) => At::Cut,
        }
    }
}

/// The progress of a build that, each time the build's claim is lowered at a
/// checkpoint, gives all the process's ledger has left to another call: the build then
/// has only the plan of what it counted. At the cut it also calls `at_cut` with what was
/// counted.
struct Rival<'a> {
    checkpoint: &'a planner::Checkpoint<'a>,
    root: &'a Arc<Budget>,
    at_cut: &'a (dyn Fn(&everygraph_ingest::build::Cut<'_>) + Sync),
    others: [OnceLock<Budget>; 2],
}

impl Rival<'_> {
    /// Another call takes what the ledger has left after checkpoint `at`.
    fn take(&self, at: usize) {
        let left = self.root.available();
        let other = Budget::within(self.root, left, left).expect("what the ledger has left");
        assert!(self.others[at].set(other).is_ok(), "one checkpoint {at}");
    }
}

impl everygraph_ingest::build::Progress for Rival<'_> {
    fn identifiers(
        &self,
        read: &everygraph_ingest::build::Identifiers,
    ) -> Result<(), InsufficientBudget> {
        self.checkpoint.identifiers(read)
    }

    fn checkpoint(
        &self,
        cut: &everygraph_ingest::build::Cut<'_>,
    ) -> Result<everygraph_ingest::build::MappedRows, InsufficientBudget> {
        (self.at_cut)(cut);
        let rows = self.checkpoint.checkpoint(cut)?;
        self.take(0);
        Ok(rows)
    }

    fn transposition(
        &self,
        cut: &everygraph_ingest::build::Transposition<'_>,
    ) -> Result<(), InsufficientBudget> {
        self.checkpoint.transposition(cut)?;
        self.take(1);
        Ok(())
    }
}

/// The build of `text`, read in blocks of `block` bytes, as `input` on `cores` threads
/// within `budget` ([`Built`]).
fn gated(
    text: &[u8],
    block: usize,
    input: &BuildInput,
    host: impl Into<Host>,
    budget: u64,
) -> Built {
    gated_with(text, block, input, host.into(), budget, &|_| {})
}

/// [`gated`], calling `at_cut` at the cut ([`Rival`]).
fn gated_with(
    text: &[u8],
    block: usize,
    input: &BuildInput,
    host: Host,
    budget: u64,
    at_cut: &(dyn Fn(&everygraph_ingest::build::Cut<'_>) + Sync),
) -> Built {
    measured(text, block, input, host, budget, at_cut, false).0
}

/// [`gated`] of identifiers that may be chosen against the dictionary's hash: the
/// dictionary may fail on its budget once they are read, and the build is planned again
/// ([`Named::replanned`]).
fn gated_replanning(
    text: &[u8],
    block: usize,
    input: &BuildInput,
    host: Host,
    budget: u64,
) -> Built {
    measured(text, block, input, host, budget, &|_| {}, true).0
}

/// [`gated_with`], and the two figures a read's result compares (P-9): the most the
/// build's own budget held, and what its plans counted for that budget. Unless
/// `replanning`, the dictionary never fails on its budget once the identifiers are read.
fn measured(
    text: &[u8],
    block: usize,
    input: &BuildInput,
    host: Host,
    budget: u64,
    at_cut: &(dyn Fn(&everygraph_ingest::build::Cut<'_>) + Sync),
    replanning: bool,
) -> (Built, u64, u64) {
    use everygraph_ingest::build::{Silent, build};
    use everygraph_ingest::hooks::open_with_chunk;
    use everygraph_ingest::ids::MemoryScratch;
    let m = host.machine();
    let plan = planner::build(input, &m, &request(budget, forced(&m))).unwrap();
    if !plan.fits() {
        return (Built::Before, 0, 0);
    }
    let root = planner::process_ledger(budget, host.pages()).unwrap();
    let (plan, claim) = plan.admit(&root).unwrap();
    let memory = Memory::from(Arc::clone(&claim));
    let reader = open_with_chunk(MemorySource::new(text), &text_options(text), block);
    let checkpoint = planner::Checkpoint::new(&plan, &memory, &Silent).measuring(&claim);
    let rival = Rival {
        checkpoint: &checkpoint,
        root: &root,
        at_cut,
        others: [OnceLock::new(), OnceLock::new()],
    };
    let built = par::with_threads(threads(host.cores), || {
        let sink = MemorySource::new(Vec::new());
        build(
            &reader.unwrap(),
            plan.options(),
            &memory,
            &MemoryScratch,
            sink,
            &rival,
        )
        .and_then(|unfinished| unfinished.commit(Provenance::default()))
        .map(|(sink, _)| sink.into_inner())
    })
    .unwrap();
    assert!(
        replanning || !checkpoint.replanned(),
        "at {budget}: the dictionary failed on its budget once the identifiers were read"
    );
    // What the plans of the checkpoints count for the build's own budget is what the
    // peak of that budget measures (P-9): never below it, and within the budget.
    let (estimate, peak) = (checkpoint.run_bytes(), claim.peak());
    assert!(
        peak <= estimate && estimate <= plan.ledger(),
        "at {budget}: a peak of {peak}, an estimate of {estimate}"
    );
    let built = match (built, checkpoint.refusal()) {
        (Ok(bytes), None) => {
            // A build that reached its cut has counted what it holds: the plan made
            // there has a bound, which the plan before the read has not.
            let counted = checkpoint.counted().expect("a build that completed");
            assert!(counted.bounded() && !plan.bounded(), "at {budget}");
            Built::Done(bytes)
        }
        (Err(_), Some(refusal)) => {
            let doc = json(&refusal.to_json());
            check_schema("error:1", &doc);
            assert_eq!(doc["when"], "checkpoint");
            let needs = doc["needs_bytes"].as_u64().unwrap();
            let exact = !doc["smallest_budget_bytes"].is_null();
            if exact {
                assert_eq!(doc["smallest_budget_bytes"], needs);
            }
            let ways = &refusal.ways_forward;
            let one = (ways.len() == 2).then(|| ways[0].needs_bytes.unwrap());
            let one_note = (ways.len() == 2).then(|| ways[0].note);
            let identifiers = checkpoint.identified().is_some_and(|p| !p.fits());
            Built::AtCut(Named {
                identifiers,
                needs,
                exact,
                one,
                one_note,
                replanned: checkpoint.replanned(),
            })
        }
        (Err(e), None) if rival.others[0].get().is_some() => Built::Past(e.to_string()),
        (Err(e), None) => Built::Failed(e.to_string()),
        (Ok(_), Some(refusal)) => panic!("a build that completed was refused: {refusal:?}"),
    };
    (built, peak, estimate)
}

/// The bytes of the graph of `text` as `input` built on `cores` threads with no limit.
fn unlimited(text: &[u8], block: usize, input: &BuildInput, cores: usize) -> Vec<u8> {
    use everygraph_ingest::build::{Silent, build};
    use everygraph_ingest::hooks::open_with_chunk;
    use everygraph_ingest::ids::MemoryScratch;
    let reader = open_with_chunk(MemorySource::new(text), &text_options(text), block);
    let mut options = input.options;
    options.threads = threads(cores);
    par::with_threads(threads(cores), || {
        build(
            &reader.unwrap(),
            &options,
            &Memory::unlimited(),
            &MemoryScratch,
            MemorySource::new(Vec::new()),
            &Silent,
        )
        .and_then(|u| u.commit(Provenance::default()))
        .map(|(sink, _)| sink.into_inner())
    })
    .unwrap()
    .unwrap()
}

proptest! {
    #![proptest_config(everygraph_oracle::strategies::config(64))]

    /// A build is planned through the holders its own rules declare, stage by stage, each
    /// with the reserve of the build's threads, on the most threads up to those asked that
    /// fit (all of them when none fits), and with the rows
    /// it maps only where it fits with them; it is refused, before any work, exactly when
    /// a stage at its least, with no rows mapped, does not fit. The refusal names
    /// the least of the whole build on one
    /// thread, with `--threads 1` where the build would take more, and the least on all
    /// its threads when the two round apart (P-14); the plan of each way fits. The holders
    /// of no bound give the plan none, so the refusal names no smallest budget.
    #[test]
    fn a_build_is_planned_through_its_own_holders(
        rows in 1_u64..20_000,
        nodes in 1_u64..50_000,
        block in 4_096_usize..65_536,
        directed: bool,
        cores in 1_usize..17,
        budget in 0_u64..(256 << 20),
    ) {
        use everygraph_ingest::build::needs;
        let (_, input) = build_input(rows, nodes, block, directed);
        let m = Machine { cores: threads(cores), ..machine() };
        let plan = planner::build(&input, &m, &request(budget, Force::default())).unwrap();
        // A stage's bytes on `t` threads: its holders, each at its least (the test's
        // machine rounds no pages), and the reserve of the threads beside them.
        let peak = |declared: &everygraph_ingest::build::BuildNeeds, t| {
            declared.stages.iter().map(|s| {
                let held: u64 = s.needs.iter().map(|n| n.least).sum();
                held + reserve(t, FileBytes::NONE, held)
            }).max().unwrap()
        };
        let fits_on = |t| {
            let mut options = input.options;
            options.threads = threads(t);
            peak(&needs(&input.sample, &options, 0), t) <= budget
        };
        let t = (1..=cores).rev().find(|&t| fits_on(t)).unwrap_or(cores);
        prop_assert_eq!(plan.threads().get(), t);
        let peak = |declared: &everygraph_ingest::build::BuildNeeds| peak(declared, t);
        let ledger = everygraph_core::ledger_within(budget, t, FileBytes::NONE);
        let kept = needs(&input.sample, plan.options(), ledger);
        let given_back = needs(&input.sample, plan.options(), 0);
        prop_assert_eq!(plan.fits(), peak(&given_back) <= budget);
        let declared = if peak(&kept) <= budget { kept } else { given_back };
        let names: Vec<&str> = plan.stages().iter().map(|s| s.name).collect();
        prop_assert_eq!(names, vec!["identifiers", "counting", "filling", "writing"]);
        for (stage, need) in plan.stages().iter().zip(&declared.stages) {
            let (outside, ledger) = stage.holders.split_last().unwrap();
            prop_assert_eq!(outside.name, "memory outside the ledger");
            let kept: Vec<_> = need.needs.iter().filter(|n| n.most != Some(0)).collect();
            prop_assert_eq!(ledger.len(), kept.len());
            for (h, n) in ledger.iter().zip(kept) {
                prop_assert_eq!((h.name, h.least, h.most, h.elastic), (n.name, n.least, n.most, n.elastic));
            }
            let planned: u64 = ledger.iter().map(planner::PlanHolder::planned).sum();
            prop_assert_eq!(stage.bytes, planned + reserve(t, FileBytes::NONE, planned));
        }
        prop_assert!(!plan.bounded());
        let least = plan.peak_bytes();
        if !plan.fits() {
            let refusal = plan.refusal().unwrap();
            let doc = json(&refusal.to_json());
            check_schema("error:1", &doc);
            prop_assert_eq!(&doc["smallest_budget_bytes"], &Value::Null);
            // The least at its own budget, where the rows it maps once may be kept.
            let all = doc["needs_bytes"].as_u64().unwrap();
            prop_assert!(all >= least);
            let alone = Machine { cores: threads(1), ..m };
            let one = planner::build(&input, &alone, &request(0, Force::default())).unwrap();
            let one = json(&one.refusal().unwrap().to_json())["needs_bytes"].as_u64().unwrap();
            // Threads fall until the plan fits: one thread does not.
            prop_assert!(one > budget);
            let ways = &refusal.ways_forward;
            let apart = cores > 1 && planner::rounded(one) != planner::rounded(all);
            prop_assert_eq!(ways.len(), if apart { 2 } else { 1 }, "{:?}", ways);
            let on = |w: &planner::Way, cores| {
                let budget = w.needs_bytes.unwrap().max(budget);
                let m = Machine { cores: threads(cores), ..m };
                planner::build(&input, &m, &request(budget, Force::default())).unwrap()
            };
            if apart {
                let way = &ways[0];
                prop_assert_eq!(way.needs_bytes, Some(one));
                let alone = planner::Change::Budget {
                    memory: Some(one),
                    threads: Some(threads(1)),
                };
                prop_assert_eq!(way.change, alone);
                prop_assert!(on(way, 1).fits());
            }
            let way = ways.last().unwrap();
            prop_assert_eq!(way.needs_bytes, Some(all));
            let every = planner::Change::Budget {
                memory: Some(all),
                threads: None,
            };
            prop_assert_eq!(way.change, every);
            prop_assert!(on(way, cores).fits());
        }
    }
}

/// D27, refined: a build whose stages after its cut do not fit at the least its sample
/// allows is refused before any work, also where what it holds until its cut fits, since
/// its cut would refuse it with all its input read. From that least on it is admitted, and
/// holds its budget until its cut decides it: the budget is its peak's value and high
/// end (P-7, as a call admitted to its checkpoint).
#[test]
fn a_build_its_cut_would_refuse_is_refused_before_any_work() {
    // One block, whose index and spill buffers after the cut pass what the counting
    // holds before it.
    let (_, input) = build_input(100_000, 300_000, 4 << 20, false);
    let least = admitted_least(&input, 1);
    let m = Machine {
        cores: threads(1),
        ..machine()
    };
    let at = |budget| planner::build(&input, &m, &request(budget, forced(&m))).unwrap();
    let below = at(least - 1);
    let to_cut = below.stages()[..2].iter().map(|s| s.bytes).max().unwrap();
    assert!(
        to_cut < least - 1,
        "what it holds until its cut fits: {to_cut} of {least}"
    );
    let refusal = json(&below.refusal().unwrap().to_json());
    assert!(refusal.get("when").is_none(), "{refusal}");
    assert_eq!(refusal["needs_bytes"], least);
    let plan = at(least);
    assert!(plan.fits());
    let [peak, ..] = plan.estimates();
    assert_eq!((peak.value, peak.high), (least, least));
    assert!(peak.low <= least);
}

/// A build run in a budget its plan does not fit, as a caller that does not admit it
/// first would run it, ends before its first read (`Progress::admit`): it begins no phase,
/// holds nothing, and its checkpoint gives the plan's refusal. At half the least and one
/// byte below it, on one thread and on four, on one block and on several.
#[test]
fn a_build_below_its_least_is_refused_before_its_first_read() {
    use everygraph_ingest::build::{BuildError, BuildPhase, Progress, build};
    use everygraph_ingest::hooks::open_with_chunk;
    use everygraph_ingest::ids::MemoryScratch;
    /// The phases begun.
    #[derive(Default)]
    struct Begun(Mutex<Vec<BuildPhase>>);
    impl Progress for Begun {
        fn begin(&self, phase: BuildPhase, _: Option<u64>) {
            self.0.lock().unwrap().push(phase);
        }
    }
    for (rows, nodes, block) in [(100_000, 300_000, 4 << 20), (20_000, 5_000, 1 << 14)] {
        let (text, input) = build_input(rows, nodes, block, false);
        for cores in [1, 4] {
            let least = admitted_least(&input, cores);
            for budget in [least / 2, least - 1] {
                let m = Machine {
                    cores: threads(cores),
                    ..machine()
                };
                let plan = planner::build(&input, &m, &request(budget, forced(&m))).unwrap();
                assert!(!plan.fits(), "{cores} threads at {budget}");
                let ledger = everygraph_core::ledger_within(budget, cores, FileBytes::NONE);
                let claim = Arc::new(Budget::new(ledger));
                let memory = Memory::from(Arc::clone(&claim));
                let begun = Begun::default();
                let checkpoint = planner::Checkpoint::new(&plan, &memory, &begun);
                let reader =
                    open_with_chunk(MemorySource::new(&text[..]), &text_options(&text), block)
                        .unwrap();
                let built = par::with_threads(threads(cores), || {
                    let sink = MemorySource::new(Vec::new());
                    build(
                        &reader,
                        plan.options(),
                        &memory,
                        &MemoryScratch,
                        sink,
                        &checkpoint,
                    )
                    .map(|_| ())
                })
                .unwrap();
                let what = format!("{rows} rows, {cores} threads at {budget} of {least}");
                assert!(
                    matches!(built, Err(BuildError::Budget(_))),
                    "{what}: {built:?}"
                );
                assert!(begun.0.lock().unwrap().is_empty(), "{what}");
                assert_eq!(claim.peak(), 0, "{what}");
                assert_eq!(checkpoint.refusal(), plan.refusal(), "{what}");
            }
        }
    }
}

/// The blocks that a process keeps after it freed them leave room for the whole reserve
/// of a build ([`WithinBudget`]), at the smallest budget it completes in and above it, with
/// and without the transposition that writes an in-adjacency.
#[test]
fn kept_blocks_leave_room_for_the_whole_reserve_of_a_build() {
    use everygraph_ingest::build::{Silent, build};
    use everygraph_ingest::hooks::open_with_chunk;
    use everygraph_ingest::ids::MemoryScratch;
    static FULL: Full = Full::new();
    let pages = Pages::new("full", &Global).keeping(&FULL);
    let block = 1 << 14;
    for in_adjacency in [false, true] {
        let (text, mut input) = build_keys(60_000, 20_000, block, true, true);
        input.options.in_adjacency = in_adjacency;
        let mut least = admitted_least(&input, 1);
        while let Built::AtCut(named) = gated(&text, block, &input, 1, least) {
            least = named.needs;
        }
        for budget in [least, least + (4 << 20)] {
            let one = Machine {
                cores: threads(1),
                ..machine()
            };
            let plan = planner::build(&input, &one, &request(budget, forced(&one)));
            let root = planner::process_ledger(budget, pages).unwrap();
            let (plan, claim) = plan.unwrap().admit(&root).unwrap();
            let hook = WithinBudget {
                budget,
                pages: &FULL,
                beside: 0,
                files: FileBytes::NONE,
                seen: AtomicU64::new(0),
            };
            hook.check(0, 1);
            let run = Hooked::new(claim, hook);
            let memory = run.memory();
            let reader = open_with_chunk(MemorySource::new(&text[..]), &text_options(&text), block);
            let checkpoint = planner::Checkpoint::new(&plan, &memory, &Silent);
            let sink = MemorySource::new(Vec::new());
            build(
                &reader.unwrap(),
                plan.options(),
                &memory,
                &MemoryScratch,
                sink,
                &checkpoint,
            )
            .and_then(|unfinished| unfinished.commit(Provenance::default()))
            .unwrap_or_else(|e| panic!("at {budget}: {e}"));
            let seen = run.hook.seen.load(Ordering::Relaxed);
            assert!(seen > 10, "{seen} reservations");
        }
    }
}

/// A build whose threads fell below those asked and that is refused at a checkpoint
/// names those threads in its ways: each way followed as written, its budget and its
/// threads as the most threads, completes, or is refused at the next checkpoint with a
/// way that does. A way that named the budget alone would let the build planned again
/// take more threads, which that budget does not hold. 250,000 rows `i i+1000000` and a
/// hub that only the cut knows ([`with_late_hubs`]), on up to 8 threads, at budgets between
/// the least on one thread and the least on eight.
#[test]
fn a_way_of_a_build_whose_threads_fell_completes_as_written() {
    use everygraph_ingest::build::{Silent, build};
    use everygraph_ingest::hooks::open_with_chunk;
    use everygraph_ingest::ids::MemoryScratch;
    let wide: Vec<u8> = (0..250_000_u64)
        .flat_map(|i| format!("{i} {}\n", i + 1_000_000).into_bytes())
        .collect();
    let text = with_late_hubs(wide, 1, 1_500_000, false);
    let block = 1 << 20;
    let input = {
        let reader = open_with_chunk(MemorySource::new(&text[..]), &text_options(&text), block);
        let sample =
            everygraph_ingest::build::Sample::within(&reader.unwrap(), &Memory::unlimited())
                .unwrap()
                .unwrap();
        let graph = everygraph_ingest::build::GraphOptions::default();
        let options = everygraph_ingest::build::BuildOptions::new(graph, threads(1));
        BuildInput { sample, options }
    };
    let m = Machine {
        cores: threads(8),
        ..machine()
    };
    // The build at `budget` on at most `most` threads: its threads, and the refusal of its
    // checkpoint, if any.
    let run = |budget: u64, most: NonZeroUsize| {
        let ask = Request {
            memory: Some((budget, Origin::Argument)),
            threads: Some((most, Origin::Argument)),
            ..Request::default()
        };
        let plan = planner::build(&input, &m, &ask).unwrap();
        assert!(plan.fits(), "at {budget} on {most} threads");
        let root = planner::process_ledger(budget, Pages::HEAP).unwrap();
        let (plan, claim) = plan.admit(&root).unwrap();
        let memory = Memory::from(claim);
        let reader =
            open_with_chunk(MemorySource::new(&text[..]), &text_options(&text), block).unwrap();
        let checkpoint = planner::Checkpoint::new(&plan, &memory, &Silent);
        let built = par::with_threads(plan.threads(), || {
            let sink = MemorySource::new(Vec::new());
            build(
                &reader,
                plan.options(),
                &memory,
                &MemoryScratch,
                sink,
                &checkpoint,
            )
            .and_then(|u| u.commit(Provenance::default()))
            .map(|_| ())
        })
        .unwrap();
        assert_eq!(built.is_ok(), checkpoint.refusal().is_none(), "at {budget}");
        (plan.threads(), checkpoint.refusal().cloned())
    };
    let one = admitted_least(&input, 1);
    let all = admitted_least(&input, 8);
    let mut refused = 0;
    for budget in [one, one + (all - one) / 3, one + (all - one) * 2 / 3] {
        let (fell, refusal) = run(budget, threads(8));
        assert!(fell < threads(8), "at {budget}");
        let Some(refusal) = refusal else { continue };
        refused += 1;
        for way in &refusal.ways_forward {
            let mut way = way.clone();
            for step in 0..3 {
                let planner::Change::Budget {
                    memory,
                    threads: on,
                } = way.change
                else {
                    panic!("at {budget}: {way:?}");
                };
                // A way that names no threads keeps those asked.
                let on = on.unwrap_or(threads(8));
                let at = memory.unwrap_or(budget);
                let (took, again) = run(at, on);
                assert_eq!(took, on, "at {budget}, step {step}: the threads named");
                match again {
                    None => break,
                    Some(r)
                        if step < 2
                            && r.shortfall
                                .as_ref()
                                .unwrap()
                                .smallest_budget_bytes
                                .is_none() =>
                    {
                        way = r.ways_forward.last().unwrap().clone();
                    }
                    Some(r) => panic!("at {budget}, step {step}: followed {at} on {on}: {r:?}"),
                }
            }
        }
    }
    assert!(
        refused > 0,
        "no budget of the band was refused at a checkpoint"
    );
}

/// The smallest budget a build of `input` on `host` is admitted in: the one that the
/// refusal of the budget a byte below names.
fn admitted_least(input: &BuildInput, host: impl Into<Host>) -> u64 {
    let host = host.into();
    let m = host.machine();
    let admits = |b| {
        planner::build(input, &m, &request(b, forced(&m)))
            .unwrap()
            .fits()
    };
    let mut admitted = 0_u64;
    let mut step = 1 << 32;
    while step > 0 {
        if !admits(admitted + step - 1) {
            admitted += step;
        }
        step /= 2;
    }
    let below = planner::build(input, &m, &request(admitted - 1, forced(&m))).unwrap();
    let named = below.refusal().unwrap().shortfall.as_ref().unwrap();
    assert_eq!(named.needs_bytes, admitted, "{host:?}: the budget named");
    admitted
}

/// A build of `case` admitted before any work is decided at its checkpoints (P-22): it
/// completes, or it is refused with `when: "checkpoint"` and a smallest budget S, the
/// same at every budget below S that reaches that checkpoint. At S and at any larger
/// budget it completes, with the bytes of a build with no limit, in the plan of what
/// it counted once another call holds the rest of the process's ledger; the least it
/// names on one thread completes on one thread. At the cut, the plan of what was
/// counted fits exactly the budgets from its smallest on: none below, every one
/// above, also where the rows the counting pass keeps mapped are kept at one budget
/// and not at a smaller one (the larger inputs). Below the smallest budget that
/// reaches the cut it is refused before any work, but where the input has several
/// blocks and the first has fewer identifiers than the input, where a holder those
/// identifiers size may still be refused before the cut. With an in-adjacency to
/// follow, whose transposition makes a cut of its own, the first cut names the least
/// the out-adjacency needs and does not call it exact; at that least the build
/// completes, or the transposition's cut refuses it with an exact S. A refusal once the
/// identifiers are read names the least that reaches the cut, and its way on one thread
/// reaches the cut on one thread. Identifiers not chosen against the hash never make the
/// dictionary fail on its budget.
fn decided_at_its_cut(case: &Case, paged: bool, budgets: (u64, u64)) -> Result<(), TestCaseError> {
    let (text, input) = case.input();
    let host = Host {
        cores: case.cores,
        paged,
    };
    decided(&text, &input, case.block, host, budgets).map(|_| ())
}

/// [`decided_at_its_cut`] for the build of `text` as `input` on `host`: the checkpoints
/// that refused it, each at the budget the one before names.
fn decided(
    text: &[u8],
    input: &BuildInput,
    block: usize,
    host: Host,
    (between, above): (u64, u64),
) -> Result<Vec<At>, TestCaseError> {
    let cores = host.cores;
    let follows = input.options.graph.directed && input.options.in_adjacency;
    let mut refused = Vec::new();
    let m = host.machine();
    let admitted = admitted_least(input, host);
    prop_assert_eq!(gated(text, block, input, host, admitted - 1), Built::Before);
    let mut reach = admitted;
    // What the plan of what was counted says at the cut, budget by budget, and the
    // smallest budget it fits.
    let swept: Mutex<(Vec<(u64, bool)>, u64)> = Mutex::new((Vec::new(), 0));
    let named = loop {
        let sweep = |cut: &everygraph_ingest::build::Cut<'_>| {
            let plan = planner::build(input, &m, &request(reach, forced(&m))).unwrap();
            let at = |b: u64| {
                let plan = planner::build(input, &m, &request(b, forced(&m))).unwrap();
                plan.counted(cut).fits()
            };
            let s = plan
                .counted(cut)
                .refusal()
                .map_or(reach, |r| r.shortfall.as_ref().unwrap().needs_bytes);
            let mut points: Vec<u64> = (0..=128)
                .map(|i| reach + (s + (4 << 20) - reach) * i / 128)
                .collect();
            points.extend([s - 1, s, s + 1]);
            points.retain(|&b| b >= reach);
            *swept.lock().unwrap() = (points.into_iter().map(|b| (b, at(b))).collect(), s);
        };
        match gated_with(text, block, input, host, reach, &sweep) {
            // The least that reaches the cut, which the build reaches there.
            Built::AtCut(named) if named.identifiers => {
                prop_assert!(
                    reach == admitted && named.needs > reach && !named.exact,
                    "at {}: {:?}",
                    reach,
                    named
                );
                // The way on one thread reaches the cut there.
                if let Some(one) = named.one {
                    let alone = gated(text, block, input, host.on_one(), one);
                    prop_assert!(
                        matches!(alone, Built::Done(..))
                            || matches!(alone, Built::AtCut(n) if !n.identifiers),
                        "1 thread at {}: {:?}",
                        one,
                        alone
                    );
                }
                refused.push(named.at());
                reach = named.needs;
            }
            Built::AtCut(named) => break Some(named),
            Built::Done(..) => break None,
            Built::Failed(e) => prop_assert!(false, "refused before the cut at {}: {}", reach, e),
            Built::Past(e) => prop_assert!(false, "refused past the cut at {}: {}", reach, e),
            Built::Before => prop_assert!(false, "{} admitted, then not", reach),
        }
    };
    // The plan of what was counted at the first cut fits from its smallest budget on,
    // and nowhere below that the build reaches its cut. A refusal names it, but for
    // the transposition's, which comes once the first cut fits.
    let (points, first) = std::mem::take(&mut *swept.lock().unwrap());
    for &(b, fits) in &points {
        prop_assert_eq!(
            fits,
            b >= first,
            "at {} the counted plan fits: {}; S = {}",
            b,
            fits,
            first
        );
    }
    match named {
        Some(n) if follows && n.exact => prop_assert!(first <= reach, "{} {}", first, reach),
        Some(n) => prop_assert_eq!(n.needs, first),
        None => prop_assert_eq!(first, reach),
    }
    // The budgets from which the refusal that names S is made.
    let (from, named) = match named {
        Some(n) if !n.exact => {
            prop_assert!(follows, "not exact without an in-adjacency: {:?}", n);
            refused.push(n.at());
            match gated(text, block, input, host, n.needs) {
                Built::AtCut(then) => {
                    prop_assert!(then.exact, "at {}: {:?}", n.needs, then);
                    (n.needs, Some(then))
                }
                Built::Done(..) => (n.needs, None),
                other => return Err(TestCaseError::fail(format!("at {}: {other:?}", n.needs))),
            }
        }
        named => (reach, named),
    };
    refused.extend(named.map(|n| n.at()));
    let least = named.map_or(from, |n| n.needs);
    let at_least = match gated(text, block, input, host, least) {
        Built::Done(bytes) => bytes,
        other => return Err(TestCaseError::fail(format!("at {least}: {other:?}"))),
    };
    let options = *planner::build(input, &m, &request(least, forced(&m)))
        .unwrap()
        .options();
    let with = BuildInput {
        options,
        ..input.clone()
    };
    let bytes = unlimited(text, block, &with, cores);
    prop_assert!(
        at_least == bytes,
        "the graph differs from the one built with no limit"
    );
    let larger = gated(text, block, input, host, least + above);
    prop_assert!(
        larger == Built::Done(bytes),
        "at {} + {}: {:?}",
        least,
        above,
        larger
    );
    if let Some(named) = named {
        // The same S at every budget below it that reaches its checkpoint.
        for b in [least - 1, from + (least - from) * between / 1_000] {
            let at = gated(text, block, input, host, b);
            prop_assert!(
                matches!(at, Built::AtCut(n) if n.needs == least && n.exact),
                "at {}: {:?}",
                b,
                at
            );
        }
        if let Some(one) = named.one {
            let alone = gated(text, block, input, host.on_one(), one);
            prop_assert!(
                matches!(alone, Built::Done(..)),
                "1 thread at {}: {:?}",
                one,
                alone
            );
        }
    }
    Ok(refused)
}

/// [`decided_at_its_cut`] on random inputs ([`inputs`]), in four runs at once: a case
/// builds its graph about ten times, and a case of a million rows takes seconds for each.
#[test]
fn a_build_is_decided_at_its_cut_with_the_exact_smallest_budget() {
    use proptest::test_runner::{Config, TestRunner};

    const AT_ONCE: u32 = 4;
    let config = Config {
        source_file: Some(file!()),
        ..everygraph_oracle::strategies::config(tier().pick(8_u32, 24, 240).div_ceil(AT_ONCE))
    };
    let budgets = (0_u64..1_000, 0_u64..(4 << 20));
    std::thread::scope(|scope| {
        let runs: Vec<_> = (0..AT_ONCE)
            .map(|_| {
                scope.spawn(|| {
                    let mut runner = TestRunner::new(config.clone());
                    let run = runner.run(
                        &(inputs(), any::<bool>(), budgets.clone()),
                        |(case, paged, budgets)| decided_at_its_cut(&case, paged, budgets),
                    );
                    if let Err(failed) = run {
                        panic!("{failed}\n{runner}");
                    }
                })
            })
            .collect();
        for run in runs {
            if let Err(panic) = run.join() {
                std::panic::resume_unwind(panic);
            }
        }
    });
}

/// [`decided_at_its_cut`] on the inputs that failed it once: text identifiers on 5 threads
/// and on 1, 150,708 rows in blocks of 316 KiB on 6 threads, 687 rows over 218,545
/// integers, and one row on 2 threads.
#[test]
fn the_inputs_that_failed_once_are_decided_at_their_cut() {
    let case = |rows, nodes, block, directed, names, cores| Case {
        rows,
        nodes,
        block,
        directed,
        in_adjacency: false,
        names,
        shape: InputShape::PLAIN,
        cores,
    };
    for c in [
        case(6_776, 93_819, 4_096, false, Names::TEXT, 5),
        case(7_125, 8_099, 4_096, false, Names::TEXT, 1),
        case(150_708, 293_102, 323_569, true, Names::TEXT, 6),
        case(687, 218_545, 8_931, false, Names::INTEGERS, 1),
        case(1, 2, 4_096, false, Names::INTEGERS, 2),
    ] {
        for paged in [false, true] {
            decided_at_its_cut(&c, paged, (0, 0)).unwrap();
        }
    }
}

/// The budgets that a build's refusals name hold on inputs whose lists take the memory
/// apart in every way: a path, whose rounds are many and whose buckets are full; the same,
/// directed; rows sorted by their source; text identifiers; and random rows with a hub at
/// their end, which only the cut knows. On 1, 4 and 16 threads, [`decided`]: one byte below
/// each budget named the build is refused, there it goes on, and at every larger one it
/// completes. Where no list is long, no cut refuses what the checkpoint of the identifiers
/// lets through. The same of an input that was not sampled.
#[test]
fn the_budgets_a_build_names_hold_whatever_the_lists() {
    use everygraph_ingest::build::{BuildOptions, Duplicates, GraphOptions, Sample};
    use everygraph_ingest::hooks::open_with_chunk;
    let rows = |rows: &mut dyn Iterator<Item = (u64, u64)>, name: &str| {
        rows.flat_map(|(s, t)| format!("{name}{s}\t{name}{t}\n").into_bytes())
            .collect::<Vec<u8>>()
    };
    let random = |n: u64, nodes: u64| {
        let mut state = n;
        let mut next = move || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            (state >> 33) % nodes
        };
        (0..n).map(move |_| (next(), next())).collect::<Vec<_>>()
    };
    let path = rows(&mut (0..300_000).map(|i| (i, i + 1)), "");
    let mut sorted = random(400_000, 50_000);
    sorted.sort_unstable();
    let sorted = rows(&mut sorted.into_iter(), "");
    let text = rows(&mut random(150_000, 80_000).into_iter(), "node-");
    let hub = (0..400_000).map(|i| (1_000 + i % 20_000, 7));
    let hub = rows(&mut random(120_000, 50_000).into_iter().chain(hub), "");
    let events = Duplicates::Events;
    for (name, text, directed, duplicates, long) in [
        ("path", &path, false, events, false),
        ("directed path", &path, true, events, false),
        ("sorted rows", &sorted, false, events, false),
        ("text", &text, false, events, false),
        ("hub", &hub, true, events, true),
        ("hub, collapsed", &hub, true, Duplicates::Collapse, true),
        ("hub, summed", &hub, true, Duplicates::Sum, true),
    ] {
        let graph = GraphOptions {
            directed,
            duplicates,
            ..GraphOptions::default()
        };
        let block = 1 << 20;
        let input = input_of(text, block, BuildOptions::new(graph, threads(1)));
        let check = |input: &BuildInput, host| {
            let refused = decided(text, input, block, host, (500, 150_000));
            let refused = refused.unwrap_or_else(|e| panic!("{name}, {host:?}: {e}"));
            assert!(
                long || refused.iter().all(|&at| at == At::Identifiers),
                "{name}, {host:?}: {refused:?}"
            );
            refused
        };
        for host in [1, 4, 16].into_iter().flat_map(Host::both) {
            check(&input, host);
        }
        // A compressed input is not sampled: its rows and its blocks are a guess, that it
        // is one block too, and the read finds the real ones.
        let reader = open_with_chunk(MemorySource::new(&text[..]), &text_options(text), block);
        let reader = reader.unwrap();
        for (cores, rows, blocks) in [(1, 1_000, 1), (16, 5_000_000, 64)] {
            let guessed = BuildInput {
                sample: Sample::new(&reader, rows, blocks),
                ..input.clone()
            };
            for host in Host::both(cores) {
                let refused = check(&guessed, host);
                // The blocks read at once on 16 threads may be more than all the rest.
                let found = refused.first() == Some(&At::Identifiers);
                assert!(found || cores > 1, "{name}, {host:?}: {refused:?}");
            }
        }
    }
}

/// A build whose pairs are collapsed or summed writes no byte of a graph that it then
/// refuses for a reason its first cut knew: where the lists counted there give the pairs
/// (one row, once or many times; rows from one node), no budget is refused at the cut of
/// its transposition, from the least it is admitted in to the one it completes in.
#[test]
fn a_build_of_pairs_is_not_refused_late_for_what_its_cut_knew() {
    use everygraph_ingest::build::{BuildOptions, Duplicates, GraphOptions};
    let rows = |rows: &mut dyn Iterator<Item = (u64, u64)>| {
        rows.flat_map(|(s, t)| format!("{s}\t{t}\n").into_bytes())
            .collect::<Vec<u8>>()
    };
    let block = 1 << 20;
    for (name, text) in [
        ("one row", rows(&mut std::iter::once((1, 2)))),
        ("one row, repeated", rows(&mut (0..400_000).map(|_| (1, 2)))),
        ("one source", rows(&mut (1..400_000).map(|i| (0, i)))),
    ] {
        for duplicates in [Duplicates::Collapse, Duplicates::Sum] {
            let graph = GraphOptions {
                directed: true,
                duplicates,
                ..GraphOptions::default()
            };
            let input = input_of(&text, block, BuildOptions::new(graph, threads(1)));
            for host in [1, 4, 16].into_iter().flat_map(Host::both) {
                let what = format!("{name}, {duplicates:?}, {host:?}");
                let least = admitted_least(&input, host);
                let mut budget = least;
                while let Built::AtCut(named) = gated(&text, block, &input, host, budget) {
                    assert!(!named.exact && named.needs > budget, "{what}: {named:?}");
                    budget = named.needs;
                }
                for above in [0, 1, 1 << 12, 1 << 16, 1 << 18, 1 << 20, 1 << 22] {
                    let built = gated(&text, block, &input, host, budget + above);
                    assert!(
                        matches!(built, Built::Done(_)),
                        "{what}, {budget} + {above}"
                    );
                }
            }
        }
    }
}

/// Builds at the least the plan admits them in reach their cut, where each holder of the
/// dictionary binds: its passes (integers in one block; text identifiers in one block
/// and in many; integers too sparse for the bitmap, whose table is held while the hashed
/// form is built), the bitmap's table, and the hash function's parts beside the item
/// counts (text identifiers in one block); where the blocks read at once take 20 MiB or
/// more, beside one worker of the dictionary (several blocks of 4 MiB on 4 and 8
/// threads, one block of 24 MiB); and where the bitmap of integer identifiers is tried,
/// then given up at an identifier of 5,000,000,000 (one block, on 1 and 3 threads).
#[test]
fn builds_reach_their_cut_at_the_least_they_are_admitted_in() {
    let case = |rows, nodes, block, (directed, in_adjacency), names, cores| Case {
        rows,
        nodes,
        block,
        directed,
        in_adjacency,
        names,
        shape: InputShape::PLAIN,
        cores,
    };
    let (integers, text) = (Names::INTEGERS, Names::TEXT);
    for c in [
        case(687, 218_545, 8_931, (false, false), integers, 1),
        case(19_575, 280_269, 35_956, (false, false), text, 4),
        case(9_947, 91_532, 5_155, (true, false), text, 3),
        case(2_832, 97_598, 42_835, (true, true), text, 2),
        case(897, 146_775, 39_619, (true, false), integers, 4),
        case(301, 201_986, 4_288, (true, false), integers, 5),
        case(199_946, 295_661, 3_855_049, (true, true), text, 1),
        case(2_000_000, 1_000, 4 << 20, (false, false), integers, 4),
        case(2_000_000, 1_000, 4 << 20, (false, false), integers, 8),
        case(2_000_000, 1_000, 24 << 20, (false, false), integers, 1),
        case(5_000, 50_000, 1 << 20, (false, false), Names::Tail, 1),
        case(5_000, 50_000, 1 << 20, (false, false), Names::Tail, 3),
        case(3_000, 50_000, 1 << 20, (false, false), Names::Tail, 1),
    ] {
        let (text, input) = c.input();
        for host in Host::both(c.cores) {
            let least = admitted_least(&input, host);
            let at = gated(&text, c.block, &input, host, least);
            assert!(
                matches!(at, Built::Done(_) | Built::AtCut(_)),
                "{c:?}, {host:?} at {least}: {at:?}"
            );
        }
    }
}

/// A build whose first block counts far fewer identifiers than the input has is decided
/// once its identifiers are read, before its dictionary is built: refused there with the
/// least that reaches its cut, from where [`decided_at_its_cut`] holds. Admitted at their
/// least on the first block's count, these inputs were refused inside the dictionary's
/// passes ("id dictionary distinct keys"): text whose first rows name long identifiers
/// (9,345 rows, 139 blocks, 340 identifiers estimated of 9,212), and plain text in 9
/// blocks (19,382 estimated of 20,487).
#[test]
fn a_build_whose_first_block_undercounts_its_identifiers_is_decided_once_they_are_read() {
    use everygraph_ingest::build::Duplicates;
    let long_first = Case {
        rows: 9_345,
        nodes: 165_989,
        block: 32_941,
        directed: true,
        in_adjacency: false,
        names: Names::Text {
            long: 4_781,
            pad: 464,
        },
        shape: InputShape {
            time: true,
            duplicates: Duplicates::Sum,
            hubs: Some(Hubs::Out),
            ..InputShape::PLAIN
        },
        cores: 2,
    };
    let plain = Case {
        rows: 15_151,
        nodes: 36_267,
        block: 22_562,
        directed: false,
        in_adjacency: true,
        names: Names::TEXT,
        shape: InputShape {
            duplicates: Duplicates::Collapse,
            ..InputShape::PLAIN
        },
        cores: 3,
    };
    for c in [long_first, plain] {
        let (text, input) = c.input();
        for host in Host::both(c.cores) {
            let least = admitted_least(&input, host);
            let at = gated(&text, c.block, &input, host, least);
            assert!(
                matches!(at, Built::AtCut(n) if n.at() == At::Identifiers && !n.exact),
                "{c:?}, {host:?} at {least}: {at:?}"
            );
        }
        for paged in [false, true] {
            decided_at_its_cut(&c, paged, (0, 0)).unwrap();
        }
    }
}

/// The checkpoints that refuse the builds of `text`, its identifiers text (`kind`) or
/// detected, read in blocks of `block` bytes on `cores` threads, from the least they are
/// admitted in: each budget a checkpoint names is larger and is built in turn, and the
/// last completes with the bytes of a build with no limit. With `replanning`, the
/// identifiers may be chosen against the dictionary's hash ([`gated_replanning`]).
fn refused_from_its_least(
    text: &[u8],
    block: usize,
    host: impl Into<Host>,
    kind: Option<everygraph_ingest::ids::KeyKind>,
    replanning: bool,
) -> Vec<At> {
    use everygraph_ingest::build::{BuildOptions, GraphOptions};
    let mut options = BuildOptions::new(GraphOptions::default(), threads(1));
    options.ids.kind = kind;
    let input = input_of(text, block, options);
    let host = host.into();
    let mut budget = admitted_least(&input, host);
    let mut refused = Vec::new();
    while refused.len() < 4 {
        let built = if replanning {
            gated_replanning(text, block, &input, host, budget)
        } else {
            gated(text, block, &input, host, budget)
        };
        match built {
            Built::Done(bytes) => {
                assert!(
                    bytes == unlimited(text, block, &input, host.cores),
                    "at {budget}"
                );
                return refused;
            }
            Built::AtCut(named) if named.needs > budget => {
                refused.push(named.at());
                budget = named.needs;
            }
            other => panic!("at {budget}: {other:?}"),
        }
    }
    panic!("no budget named completes: {refused:?}");
}

/// Text of 300,000 identifiers `<prefix><i>`, one in 700 of them 60,000 bytes long (429):
/// 100 short ones, then the long ones, then the rest, each in two rows.
fn rare_long(prefix: &str) -> Vec<u8> {
    let long = |i: &u64| i.is_multiple_of(700);
    let all = 0..300_000_u64;
    let short = all.clone().filter(|i| !long(i));
    let order = (short.clone().take(100))
        .chain(all.filter(long))
        .chain(short.skip(100));
    let keys: Vec<Vec<u8>> = order
        .map(|i| {
            let mut key = format!("{prefix}{i}").into_bytes();
            if long(&i) {
                key.resize(60_000, b'x');
            }
            key
        })
        .collect();
    let mut text = Vec::new();
    for pair in keys.windows(2) {
        text.extend_from_slice(&pair.join(&b' '));
        text.push(b'\n');
    }
    text
}

/// Identifiers not chosen against the hash complete at the budget named once they are
/// read, and their dictionary never fails on its budget: a sketch of 4,096 identifiers
/// keeps 6 of 429 long ones among 300,000 on average, and none with these prefixes (about
/// one input in 350). The long ones come together in the identifiers' order, in one
/// bucket of the dictionary's order, which holds them all: where a bin with none kept
/// counts 4 in 4,096 of the identifiers, 317, the dictionary fails at the budget named
/// ("57213970 bytes needed for id dictionary order bucket"). In blocks of 1 MiB on 2
/// threads.
#[test]
fn long_identifiers_a_sketch_keeps_none_of_complete_at_the_budget_named() {
    use everygraph_ingest::ids::KeyKind;
    for prefix in ["n24_", "n468_"] {
        let text = rare_long(prefix);
        for host in Host::both(2) {
            let refused = refused_from_its_least(&text, 1 << 20, host, Some(KeyKind::Bytes), false);
            assert_eq!(refused, [At::Identifiers], "{prefix}, {host:?}");
        }
    }
}

/// `bytes` bytes of one row of the identifiers `a` and `b`, in lines of 1 KiB, most of it
/// the spaces between them: as the first block of an input, it counts few rows and few
/// identifiers, so that a build admitted at its least is decided at a checkpoint.
fn sparse_block(a: char, b: char, bytes: usize) -> Vec<u8> {
    let line = format!("{a}{b:>1022}\n").into_bytes();
    line.repeat(bytes / line.len())
}

/// Text whose first block of 64 KiB names 2 identifiers ([`sparse_block`]), then the
/// identifiers `k<i>` of `0..n` that `keep` keeps, `len(i)` bytes long, in rows of two.
fn after_two(n: u64, len: impl Fn(u64) -> usize, mut keep: impl FnMut(&[u8]) -> bool) -> Vec<u8> {
    let mut text = sparse_block('a', 'b', 64 << 10);
    let mut row = Vec::new();
    for i in 0..n {
        let mut key = format!("k{i}").into_bytes();
        key.resize(len(i).max(key.len()), b'x');
        if keep(&key) {
            row.push(key);
        }
        if row.len() == 2 {
            text.extend_from_slice(&row.join(&b' '));
            text.push(b'\n');
            row.clear();
        }
    }
    text
}

/// Identifiers chosen against the dictionary's hash with seed 0, whose first block names
/// 2, end in a refusal at a checkpoint, and each budget named completes (2 threads,
/// blocks of 64 KiB). A sketch that disagrees with its sample is read again with the
/// next seed, and the build is decided once its identifiers are read, as any other:
/// (a) 150,000 identifiers, those whose hash has its top bit set, which the sketch
/// counts as 8,478; (b) 300,000, one in six of 1,000 bytes and those whose hash is in
/// the lowest 1/32 left out, so that no long one is in the sketch. (c) 400,000, those
/// whose hash has its top bit set with seeds 0 to 2: every seed disagrees, and the build
/// is planned from the identifiers read, wherever they fall, and built with seed 3.
/// (d) 230,000 against both halves of the hash: of those whose hash is below 2^61 the
/// first 6,000, of the others those the sample leaves out. The sketch counts a quarter
/// of them and agrees with its sample; the dictionary then fails on its budget, and the
/// build is planned again from the identifiers read, wherever they fall: the one refusal
/// of that kind, and the budget it names completes.
#[test]
fn identifiers_chosen_against_the_hash_complete_at_a_budget_named() {
    use everygraph_ingest::hooks::key_hash;
    use everygraph_ingest::ids::KeyKind;
    let hi = |key: &[u8], seed| key_hash(key, seed).0;
    let top = after_two(150_000, |_| 0, |k| hi(k, 0) >> 63 == 1);
    let len = |i: u64| if i.is_multiple_of(6) { 1_000 } else { 0 };
    let long_hidden = after_two(300_000, len, |k| k.len() < 1_000 || hi(k, 0) >> 59 != 0);
    let every_seed = after_two(
        400_000,
        |_| 0,
        |k| (0..3).all(|seed| hi(k, seed) >> 63 == 1),
    );
    let mut low = 0;
    let both_halves = after_two(
        230_000,
        |_| 0,
        |k| {
            let (hi, lo) = key_hash(k, 0);
            if hi >> 61 == 0 {
                low += 1;
                low <= 6_000
            } else {
                lo.trailing_zeros() < 10
            }
        },
    );
    let decided = [At::Identifiers];
    for (text, refused) in [
        (top, &decided[..]),
        (long_hidden, &decided[..]),
        (every_seed, &decided[..]),
        (both_halves, &[At::Identifiers, At::Replanned][..]),
    ] {
        for host in Host::both(2) {
            let from_its_least =
                refused_from_its_least(&text, 64 << 10, host, Some(KeyKind::Bytes), true);
            assert_eq!(from_its_least, refused, "{host:?}");
        }
    }
}

/// Integer identifiers far above the keys the input can hold end the bitmap at once: the
/// plan counts the set with no identifier, not a bitmap up to them. 1,000 rows over
/// identifiers from 1,000,000,000 are admitted in the least of the same rows over
/// identifiers from 2^32, which the bitmap never holds.
#[test]
fn far_integers_are_planned_as_the_hashed_form() {
    let least = |from| {
        let c = Case {
            rows: 1_000,
            nodes: 100_000,
            block: 1 << 20,
            directed: false,
            in_adjacency: false,
            names: Names::Integers { from },
            shape: InputShape::PLAIN,
            cores: 1,
        };
        let (text, input) = c.input();
        let least = admitted_least(&input, 1);
        let at = gated(&text, c.block, &input, 1, least);
        assert!(matches!(at, Built::Done(_)), "{c:?} at {least}: {at:?}");
        least
    };
    assert_eq!(least(1_000_000_000), least(1 << 32));
}

/// Integer identifiers whose first block is dense (87,000 rows `2i 2i+1` in blocks of
/// 1 MiB) and whose later blocks name 3,000 more, 65,536 apart (`0 k*65536` among 8 MiB
/// of `5 7`), all below the bitmap's limit.
fn sparse_after_a_dense_block() -> Vec<u8> {
    let mut text = Vec::new();
    for i in 0..87_000_u64 {
        text.extend_from_slice(format!("{} {}\n", 2 * i, 2 * i + 1).as_bytes());
    }
    let filler = (8_usize << 20) / 4 / 3_000;
    for k in 1..=3_000_u64 {
        text.extend_from_slice(&b"5 7\n".repeat(filler));
        text.extend_from_slice(format!("0 {}\n", k * 65_536).as_bytes());
    }
    text
}

/// Integer identifiers whose first block of 64 KiB names 2 ([`sparse_block`]), then `n`
/// more, `step` apart, in rows of two.
fn integers_after_two(n: u64, step: u64) -> Vec<u8> {
    let mut text = sparse_block('0', '1', 64 << 10);
    for i in (0..n).step_by(2) {
        text.extend_from_slice(format!("{} {}\n", i * step, (i + 1) * step).as_bytes());
    }
    text
}

/// The bitmap of integer identifiers takes what its identifiers give wherever they fall,
/// 260 bytes for a range of 65,536 that has at most 96 of them, and a budget that does
/// not hold it beside the blocks read is decided at a checkpoint, as any other.
/// Identifiers 65,536 apart after a dense first block reach the cut at the admitted
/// least on 1 and 4 threads. 2,000,000 identifiers after a first block that names 2,
/// 48 apart (the dense rule keeps their bitmap, of 12 MB) and 1,000 apart (hashed, from
/// a set of 9 MB), which the admitted least does not hold: the identifiers are counted
/// without it and the build is refused once they are read, naming a budget that holds
/// the bitmap and completes. And 6,000 identifiers 65,536 apart, in rows of 2 KB after a
/// first block that names 2, in blocks of 4 MiB on one thread: the budget named once they
/// are read is the one that holds a block, their bitmap and one worker, with nothing to
/// spare, and completes.
#[test]
fn a_bitmap_larger_than_the_first_block_gives_is_decided_at_a_checkpoint() {
    for cores in [1, 4] {
        let text = sparse_after_a_dense_block();
        for host in Host::both(cores) {
            let refused = refused_from_its_least(&text, 1 << 20, host, None, false);
            assert_eq!(refused, [At::Cut], "{host:?}");
        }
    }
    for step in [48, 1_000] {
        let text = integers_after_two(2_000_000, step);
        for host in Host::both(2) {
            let refused = refused_from_its_least(&text, 64 << 10, host, None, false);
            assert_eq!(refused, [At::Identifiers], "{step} apart, {host:?}");
        }
    }
    let mut text = sparse_block('5', '7', 4 << 20);
    for k in 1..=6_000_u64 {
        text.extend_from_slice(format!("0{:>2000}\n", k * 65_536).as_bytes());
    }
    for host in Host::both(1) {
        let refused = refused_from_its_least(&text, 4 << 20, host, None, false);
        assert_eq!(
            refused,
            [At::Identifiers],
            "one worker beside a block, {host:?}"
        );
    }
}

/// A budget above the machine is a usage error (P-16), the machine's whole memory is
/// not; where the system reports no memory figure the default is the least the build
/// needs.
#[test]
fn a_build_takes_the_budget_the_machine_allows() {
    let (_, input) = build_input(1_000, 100, 4_096, false);
    let mut m = machine();
    let default = planner::build(&input, &m, &Request::default()).unwrap();
    assert!(default.fits());
    assert_eq!(default.budget(), default.peak_bytes());
    m.memory = Some(SystemMemory::new(1 << 30, 1 << 29, None, None));
    let refused = planner::build(&input, &m, &request(2 << 30, forced(&m))).unwrap_err();
    assert_eq!(refused.error, "UsageError");
    check_schema("error:1", &json(&refused.to_json()));
    assert!(planner::build(&input, &m, &request(1 << 30, forced(&m))).is_ok());
    let default = planner::build(&input, &m, &Request::default()).unwrap();
    assert_eq!(default.budget(), m.memory.unwrap().default_budget(16));
}

/// A build is admitted by one reservation of its budget, less the process's part of the
/// reserve, from the process's ledger; another build that the ledger cannot hold is
/// planned again in what is left, and runs on that plan or is refused before any work.
/// At its cut the claim is lowered to the plan of what the build counted, and the
/// ledger has the rest for other calls. A build that ran gives the ledger back all it
/// held, and makes the graph it makes with no limit.
#[test]
fn a_build_is_admitted_in_one_reservation_and_gives_it_back() {
    use everygraph_ingest::build::{Silent, build};
    use everygraph_ingest::ids::MemoryScratch;
    use everygraph_ingest::text::{TextOptions, TextReader};
    let (text, mut input) = build_input(20_000, 5_000, 16_384, true);
    // Without the in-adjacency, whose transposition takes what the budget leaves.
    input.options.in_adjacency = false;
    let m = machine();
    // Budgets in multiples of the least the build is admitted in, whatever it counts.
    let least = admitted_least(&input, m.cores.get());
    let root = planner::process_ledger(5 * least, Pages::HEAP).unwrap();
    let plan = planner::build(&input, &m, &request(3 * least, forced(&m))).unwrap();
    let (admitted, budget) = plan.admit(&root).unwrap();
    assert_eq!(root.used(), 3 * least);
    // Another build: what is left is less than its budget.
    let (second, small) = plan.admit(&root).unwrap();
    assert!(second.budget() < plan.budget() && second.fits());
    assert_eq!(root.used(), 3 * least + second.budget() - PROCESS_RESERVE);
    drop(small);
    // A ledger that another call leaves half the least: refused before any work.
    let tight = planner::process_ledger(2 * least, Pages::HEAP).unwrap();
    let busy = Budget::within(&tight, 1 << 30, 2 * least - least / 2 - PROCESS_RESERVE).unwrap();
    let within = planner::build(&input, &m, &request(2 * least, forced(&m))).unwrap();
    assert!(within.admit(&tight).unwrap_err().refusal().is_some());
    drop(busy);
    let made = |memory: &Memory, progress: &dyn everygraph_ingest::build::Progress| {
        let reader = TextReader::open_within(
            MemorySource::new(&text[..]),
            &TextOptions::default(),
            &Memory::unlimited(),
        );
        let sink = MemorySource::new(Vec::new());
        let unfinished = build(
            &reader.unwrap(),
            admitted.options(),
            memory,
            &MemoryScratch,
            sink,
            progress,
        )
        .unwrap();
        unfinished
            .commit(Provenance::default())
            .unwrap()
            .0
            .into_inner()
    };
    let memory = Memory::from(Arc::clone(&budget));
    let within = {
        let checkpoint = planner::Checkpoint::new(&admitted, &memory, &Silent);
        let within = made(&memory, &checkpoint);
        let counted = checkpoint.counted().expect("the build reached its cut");
        assert!(counted.fits() && counted.ahead_bytes() < admitted.budget());
        assert_eq!(root.used(), counted.ahead_bytes());
        within
    };
    drop((memory, budget));
    assert_eq!(root.used(), PROCESS_RESERVE);
    assert_eq!(within, made(&Memory::unlimited(), &Silent));
}

/// A build of one block, whose sample is its whole input, completes in a budget of
/// exactly the least its cut names, on one thread and on several, and is refused one byte
/// below it (P-22): the plan of what it counted holds the spill buffers the cut reserves.
/// Where that least is the cut's own, the build fails one byte below it without its
/// checkpoint too. The inputs: 250,000 rows `i i+1000000`, 500,000 nodes; and 20,000
/// random rows, directed.
#[test]
fn a_single_block_build_completes_at_its_least_and_no_lower() {
    use everygraph_ingest::build::{Silent, build};
    use everygraph_ingest::ids::MemoryScratch;
    let wide: Vec<u8> = (0..250_000_u64)
        .flat_map(|i| format!("{i} {}\n", i + 1_000_000).into_bytes())
        .collect();
    let block = 1 << 22;
    let (random, directed) = build_input(20_000, 5_000, block, true);
    let cases = [(wide, false), (random, directed.options.graph.directed)];
    for (text, directed) in cases {
        let reader = everygraph_ingest::hooks::open_with_chunk(
            MemorySource::new(&text[..]),
            &everygraph_ingest::text::TextOptions::default(),
            block,
        )
        .unwrap();
        let sample = everygraph_ingest::build::Sample::within(&reader, &Memory::unlimited())
            .unwrap()
            .unwrap();
        assert_eq!(sample.blocks, 1);
        let graph = everygraph_ingest::build::GraphOptions {
            directed,
            ..everygraph_ingest::build::GraphOptions::default()
        };
        for cores in [1, 8] {
            let mut options = everygraph_ingest::build::BuildOptions::new(graph, threads(cores));
            options.in_adjacency = false;
            let input = BuildInput { sample, options };
            for host in Host::both(cores) {
                let m = host.machine();
                let admits = |b| planner::build(&input, &m, &request(b, forced(&m))).unwrap();
                let reach = admitted_least(&input, host);
                let named = match gated(&text, block, &input, host, reach) {
                    Built::AtCut(named) => Some(named),
                    Built::Done(..) => None,
                    other => panic!("{host:?} at {reach}: {other:?}"),
                };
                let least = match named {
                    Some(named) => named.needs,
                    None => reach,
                };
                let at = gated(&text, block, &input, host, least);
                assert!(matches!(at, Built::Done(..)), "{host:?}: {least}: {at:?}");
                let below = gated(&text, block, &input, host, least - 1);
                if least > reach {
                    assert!(
                        matches!(below, Built::AtCut(n) if n.needs == least && n.exact),
                        "{host:?}: {below:?}"
                    );
                    let ledger = everygraph_core::ledger_within(least - 1, cores, FileBytes::NONE);
                    let memory =
                        Memory::from(Arc::new(Budget::new(ledger).with_pages(host.pages())));
                    let sink = MemorySource::new(Vec::new());
                    let options = *admits(least).options();
                    let plain = par::with_threads(threads(cores), || {
                        build(&reader, &options, &memory, &MemoryScratch, sink, &Silent).map(|_| ())
                    })
                    .unwrap();
                    assert!(plain.is_err(), "{host:?}, {directed}: {}", least - 1);
                } else {
                    assert_eq!(below, Built::Before, "{host:?}");
                }
            }
        }
    }
}

/// A build of `input` on `cores` threads at the smallest budget it is admitted in, or at
/// the least that reaches its cut where its read names one: what a refusal at its cut
/// names, and that budget.
///
/// # Panics
///
/// The build fails, or is refused once its identifiers are read at the least named
/// there.
fn first_cut(text: &[u8], block: usize, input: &BuildInput, host: Host) -> (Option<Named>, u64) {
    let mut least = admitted_least(input, host);
    let mut built = gated(text, block, input, host, least);
    if let Built::AtCut(named) = built
        && named.identifiers
        && named.needs > least
    {
        least = named.needs;
        built = gated(text, block, input, host, least);
    }
    match built {
        Built::AtCut(named) if !named.identifiers => (Some(named), least),
        Built::Done(..) => (None, least),
        other => panic!("{host:?} at {least}: {other:?}"),
    }
}

/// The stages of a build in which it holds the rows its counting pass maps: that pass,
/// and the one after the cut that sends the items to their buckets.
const MAPPING: [&str; 2] = ["counting", "filling"];

/// Whether a build of `input` on `cores` threads within `budget` holds mapped rows in
/// each stage of [`MAPPING`], as the plan of what `cut` counts says.
fn keeps_rows(
    input: &BuildInput,
    host: Host,
    budget: u64,
    cut: &everygraph_ingest::build::Cut<'_>,
) -> [bool; 2] {
    let m = host.machine();
    let plan = planner::build(input, &m, &request(budget, forced(&m))).unwrap();
    let counted = plan.counted(cut);
    MAPPING.map(|name| {
        counted
            .stages()
            .iter()
            .filter(|s| s.name == name)
            .any(|s| s.holders.iter().any(|h| h.name == "mapped rows"))
    })
}

/// The build of `text` within `budget` ([`gated`]), and where it held mapped rows
/// ([`keeps_rows`]), as its cut decided.
fn gated_keeps(
    text: &[u8],
    block: usize,
    input: &BuildInput,
    host: Host,
    budget: u64,
) -> (Built, Option<[bool; 2]>) {
    let kept = Mutex::new(None);
    let at_cut = |cut: &everygraph_ingest::build::Cut<'_>| {
        *kept.lock().unwrap() = Some(keeps_rows(input, host, budget, cut));
    };
    let built = gated_with(text, block, input, host, budget, &at_cut);
    (built, kept.into_inner().unwrap())
}

/// For each stage of [`MAPPING`], the least budget above `least` at which a build of
/// `text` on `cores` threads holds mapped rows in it, as the plan of what a build within
/// `least` counted says: the switches of the rule of the cut, searched up to 128
/// MiB above `least`.
fn keeps_from(
    text: &[u8],
    block: usize,
    input: &BuildInput,
    host: Host,
    least: u64,
) -> [Option<u64>; 2] {
    let found = Mutex::new([None; 2]);
    let at_cut = |cut: &everygraph_ingest::build::Cut<'_>| {
        *found.lock().unwrap() = [0, 1].map(|stage| {
            let keeps = |b| keeps_rows(input, host, b, cut)[stage];
            let (mut below, mut above) = (least, least + (128 << 20));
            if keeps(below) || !keeps(above) {
                return None;
            }
            while above - below > 1 {
                let mid = below.midpoint(above);
                if keeps(mid) {
                    above = mid;
                } else {
                    below = mid;
                }
            }
            Some(above)
        });
    };
    gated_with(text, block, input, host, least, &at_cut);
    found.into_inner().unwrap()
}

/// Builds complete at the least they name and at every budget above it, where a rule of
/// the cut binds (each budget is counted from the least, so the test holds whatever the
/// ingest's plan counts):
/// - a larger budget never refuses what a smaller one completes: the rows the counting
///   pass keeps mapped are kept past the cut only where the plan fits with them. The
///   build completes a byte below, at and a byte above each switch the plan derives:
///   where the counting pass starts to keep the rows (between it and the next switch the
///   cut gives them back), and where the cut starts to keep them too (text identifiers,
///   directed, 4 threads; integers on 8 threads, also past the budget the refusal types);
/// - the budget named on one thread completes on one thread, or reaches the cut there and
///   is refused with a budget that completes: the dictionary's working set at the cut is
///   the room it was built in (text identifiers on 4 threads);
/// - past its cut a build has room for the largest round it loads from its spill files,
///   while another call holds what the cut gave back (200,000 rows on one thread, from
///   its smallest budget to 32 MiB above it).
#[test]
fn builds_complete_at_every_budget_from_their_least() {
    for paged in [false, true] {
        complete_from_their_least(paged);
    }
}

/// [`builds_complete_at_every_budget_from_their_least`] where the pages round or not.
fn complete_from_their_least(paged: bool) {
    let on = |cores| Host { cores, paged };
    let done = |text: &[u8], block, input: &BuildInput, host: Host, budget| {
        let at = gated(text, block, input, host, budget);
        assert!(
            matches!(at, Built::Done(..)),
            "{host:?} at {budget}: {at:?}"
        );
    };
    let block = 2_860_849;
    let (text, mut input) = build_keys(165_279, 263_232, block, true, true);
    input.options.in_adjacency = false;
    let switch = |text: &[u8], block, input: &BuildInput, host: Host| {
        let (named, reach) = first_cut(text, block, input, host);
        let least = named.map_or(reach, |n| n.needs);
        let [Some(counting), Some(cut)] = keeps_from(text, block, input, host, least) else {
            panic!("{host:?}: rows kept from no budget above the least {least}");
        };
        assert!(
            least < counting && counting <= cut,
            "{least} {counting} {cut}"
        );
        let mut budgets = [
            least,
            counting - 1,
            counting,
            counting + 1,
            cut - 1,
            cut,
            cut + 1,
        ];
        budgets.sort_unstable();
        let mut budgets = budgets.to_vec();
        budgets.dedup();
        for budget in budgets {
            let (built, kept) = gated_keeps(text, block, input, host, budget);
            assert!(
                matches!(built, Built::Done(..)),
                "{host:?} at {budget}: {built:?}"
            );
            assert_eq!(
                kept,
                Some([budget >= counting, budget >= cut]),
                "{host:?} at {budget}: switches {counting}, {cut}"
            );
        }
        least
    };
    switch(&text, block, &input, on(4));
    let block = 1 << 20;
    let (text, input) = build_keys(270_000, 540_000, block, false, false);
    let least = switch(&text, block, &input, on(8));
    // The budget a refusal types is rounded up to two digits (P-14): past it.
    let typed = least.next_multiple_of(10_u64.pow(least.ilog10() - 1));
    for budget in [least.midpoint(typed), typed, typed + (2 << 20)] {
        done(&text, block, &input, on(8), budget);
    }

    // The least a refusal names on one thread completes there, or reaches the cut and
    // is refused with an exact budget that completes.
    let block = 4096;
    let (text, input) = build_keys(40_000, 16_133, block, false, true);
    let text = with_late_hubs(text, 1, 400_000, true);
    let input = input_of(&text, block, input.options);
    let at = gated(&text, block, &input, on(4), admitted_least(&input, on(4)));
    let Built::AtCut(Named { one: Some(one), .. }) = at else {
        panic!("a lower bound on one thread: {at:?}");
    };
    match gated(&text, block, &input, on(1), one) {
        Built::Done(..) => {}
        Built::AtCut(named) if named.exact => done(&text, block, &input, on(1), named.needs),
        other => panic!("1 thread at {one}: {other:?}"),
    }

    // Text identifiers on one thread.
    let block = 4096;
    let (text, input) = build_keys(12_538, 23_449, block, false, true);
    let (named, reach) = first_cut(&text, block, &input, on(1));
    done(
        &text,
        block,
        &input,
        on(1),
        named.map_or(reach, |n| n.needs),
    );

    let block = 1 << 20;
    let (text, input) = build_keys(200_000, 50_000, block, false, false);
    let (named, reach) = first_cut(&text, block, &input, on(1));
    let least = named.map_or(reach, |n| n.needs);
    for mib in [0, 2, 4, 6, 8, 10, 12, 16, 24, 32] {
        done(&text, block, &input, on(1), least + (mib << 20));
    }
}

/// A build whose first block names 2 identifiers, of an input that names 100,000, is
/// decided once its identifiers are read, where its dictionary's passes bind: at the
/// least it is admitted in, it is refused there with the least that reaches its cut; a
/// byte below that least it is refused there again; at it, on 2 threads in blocks of
/// 64 KiB, the build completes with the bytes of a build with no limit. Seeded bug: with
/// the passes planned an eighth short from there (`building -= building / 8` in
/// `Identifiers::needs`), the build fails inside them at the least named.
#[test]
fn a_build_whose_dictionary_binds_once_its_identifiers_are_read_completes_at_the_least_named() {
    use everygraph_ingest::build::{BuildOptions, GraphOptions, Sample};
    use everygraph_ingest::hooks::open_with_chunk;
    use everygraph_ingest::ids::KeyKind;
    let (block, cores) = (64 << 10, 2);
    let mut text = sparse_block('a', 'b', 64 << 10);
    for i in (0..100_000).step_by(2) {
        text.extend_from_slice(format!("n{i} n{}\n", i + 1).as_bytes());
    }
    let reader = open_with_chunk(MemorySource::new(&text[..]), &text_options(&text), block);
    let mut options = BuildOptions::new(GraphOptions::default(), threads(1));
    options.ids = options.ids.with_kind(KeyKind::Bytes);
    let input = BuildInput {
        sample: Sample::within(&reader.unwrap(), &Memory::unlimited())
            .unwrap()
            .unwrap(),
        options,
    };
    for host in Host::both(cores) {
        let least = admitted_least(&input, host);
        let at = gated(&text, block, &input, host, least);
        let Built::AtCut(Named {
            identifiers: true,
            needs,
            exact: false,
            ..
        }) = at
        else {
            panic!("at {least}: {at:?}");
        };
        let below = gated(&text, block, &input, host, needs - 1);
        assert!(
            matches!(below, Built::AtCut(Named { identifiers: true, needs: n, .. }) if n == needs),
            "at {}: {below:?}",
            needs - 1
        );
        let done = gated(&text, block, &input, host, needs);
        assert!(
            done == Built::Done(unlimited(&text, block, &input, cores)),
            "at {needs}: {done:?}"
        );
    }
}

/// A directed build with its in-adjacency, the default, whose in-lists are far longer
/// than its out-lists, at the end of its input ([`with_late_hubs`]), on 1 and 4 threads:
/// - with every event kept, its first cut counts the in-lists and decides the transposition
///   too: it is refused there, not called exact, and completes at the budget named, which
///   the transposition's cut admits; one byte below, its first cut refuses it again;
/// - with its pairs collapsed, the in-lists are known only once the out-adjacency is
///   written: its first cut lets it through, and the transposition's cut, its second
///   checkpoint, refuses it with an exact smallest budget S, also one byte below S, and S
///   completes.
///
/// A graph of out-lists far longer than its in-lists (800,000 rows from 8 nodes, on 8
/// threads) completes in the least its plan before any work admits. Each has the bytes of a
/// build with no limit, and there the claim is lowered to the plan of what the
/// transposition counted, which holds the graph identity's pass over the out-adjacency, as
/// the format counts it.
#[test]
fn a_build_with_its_in_adjacency_is_decided_at_its_cuts() {
    use everygraph_ingest::build::{BuildOptions, Duplicates, GraphOptions, Silent, build};
    use everygraph_ingest::hooks::open_with_chunk;
    use everygraph_ingest::ids::MemoryScratch;
    let block = 1 << 20;
    let directed = |duplicates| {
        let graph = GraphOptions {
            directed: true,
            duplicates,
            ..GraphOptions::default()
        };
        BuildOptions::new(graph, threads(1))
    };
    let (random, _) = build_keys(300_000, 1_000, block, true, false);
    let in_hub = with_late_hubs(random, 1, 1_000_000, false);
    let out_hubs: Vec<u8> = (0..800_000_u64)
        .flat_map(|i| format!("{} {}\n", i % 8, 8 + i / 8).into_bytes())
        .collect();
    // The refusals from the least admitted, each at the budget the one before names, and
    // whether each is called exact.
    for (text, duplicates, cores, refusals) in [
        (&in_hub, Duplicates::Events, 1, &[false][..]),
        (&in_hub, Duplicates::Events, 4, &[false]),
        (&in_hub, Duplicates::Collapse, 1, &[true]),
        (&in_hub, Duplicates::Collapse, 4, &[true]),
        (&out_hubs, Duplicates::Events, 8, &[]),
    ] {
        let input = &input_of(text, block, directed(duplicates));
        let reader =
            open_with_chunk(MemorySource::new(&text[..]), &text_options(text), block).unwrap();
        for host in Host::both(cores) {
            let what = format!("{host:?}, {duplicates:?}");
            let mut s = admitted_least(input, host);
            let mut refused = Vec::new();
            while let Built::AtCut(named) = gated(text, block, input, host, s) {
                assert!(named.needs > s, "{what}: {named:?}");
                s = named.needs;
                if named.identifiers {
                    continue;
                }
                refused.push(named.exact);
                let below = gated(text, block, input, host, s - 1);
                assert!(
                    matches!(below, Built::AtCut(n) if n.needs == s && n.exact == named.exact),
                    "{what}: {below:?}"
                );
                if let Some(one) = named.one.filter(|_| named.exact) {
                    let alone = gated(text, block, input, host.on_one(), one);
                    assert!(
                        matches!(alone, Built::Done(..)),
                        "{what}, 1 thread at {one}: {alone:?}"
                    );
                }
            }
            assert_eq!(refused, refusals, "{what}");
            let bytes = match gated(text, block, input, host, s) {
                Built::Done(bytes) => bytes,
                other => panic!("{host:?} at {s}: {other:?}"),
            };
            assert!(bytes == unlimited(text, block, input, cores), "{host:?}");
            // The claim, from the transposition's cut on.
            let m = host.machine();
            let plan = planner::build(input, &m, &request(s, forced(&m))).unwrap();
            let root = planner::process_ledger(s, host.pages()).unwrap();
            let (plan, claim) = plan.admit(&root).unwrap();
            let memory = Memory::from(claim);
            let checkpoint = planner::Checkpoint::new(&plan, &memory, &Silent);
            par::with_threads(threads(cores), || {
                build(
                    &reader,
                    plan.options(),
                    &memory,
                    &MemoryScratch,
                    MemorySource::new(Vec::new()),
                    &checkpoint,
                )
            })
            .unwrap()
            .unwrap();
            let transposed = checkpoint.transposed().expect("the transposition's cut");
            assert!(transposed.fits() && transposed.ahead_bytes() <= plan.budget());
            assert_eq!(root.used(), transposed.ahead_bytes(), "{host:?}");
            // The graph identity's pass over the out-adjacency written, as the format
            // counts it, is held once the lists are written.
            let file = Container::open(MemorySource::new(&bytes[..])).unwrap();
            let section = |name| file.section(name).unwrap().as_slice().unwrap().to_vec();
            let out = AdjacencyIndex::parse(&section("adjacency.out.index")).unwrap();
            let events = file.get("adjacency.out.events").map(|_| {
                let bytes = section("adjacency.out.events");
                AdjacencyEvents::parse(&bytes, &out).unwrap().events()
            });
            let mut longest: Vec<u64> = out.degrees(0..out.nodes()).map(u64::from).collect();
            longest.sort_unstable_by(|a, b| b.cmp(a));
            longest.truncate(cores);
            let pass = identity::pass_bytes(
                u64::from(out.nodes()),
                out.entries(),
                out.data_bytes(),
                events,
                &longest,
                host.pages().rounding(),
            );
            let sealing = transposed
                .stages()
                .iter()
                .find(|s| s.name == "sealing")
                .unwrap();
            let held: u64 = sealing
                .holders
                .iter()
                .filter(|h| h.name == "graph identity")
                .map(|h| h.least)
                .sum();
            assert!(held >= pass, "{host:?}: {held} held for a pass of {pass}");
        }
    }
}

/// The out-of-memory test of `SQLite` on a build (`docs/ux-contract.md` P-22): with the
/// k-th reservation of the build refused, for every k up to the last, the build fails
/// with the memory error of that reservation, or with the refusal of its checkpoint, and
/// its output holds no graph, nothing that opens as a graph file; or it goes on without
/// that memory (a holder that takes more only when the budget has room) and writes the
/// bytes of a build with no limit, which `verify --deep` accepts. Either way the
/// process's ledger holds what it held before. A build with no reservation refused
/// completes.
/// Integer and text identifiers, undirected and directed with its in-adjacency, in
/// memory and with items spilled to scratch, in the least budget the build completes in.
#[test]
fn a_build_whose_kth_reservation_is_refused_writes_no_graph() {
    use everygraph_core::MemoryError;
    use everygraph_format::verify::{Depth, verify};
    use everygraph_ingest::build::{BuildError, Silent, build};
    use everygraph_ingest::hooks::open_with_chunk;
    use everygraph_ingest::ids::MemoryScratch;
    use everygraph_io::{FileSink, FileSource};

    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("planner-build-faults");
    std::fs::create_dir_all(&dir).unwrap();
    let block = 1 << 12;
    let (mut failed, mut went_on) = (0, 0);
    for (case, (rows, nodes, directed, text_keys, spill)) in [
        (4000, 600, false, false, false),
        (4000, 600, true, true, false),
        (30_000, 2000, true, false, true),
    ]
    .into_iter()
    .enumerate()
    {
        let (text, input) = build_keys(rows, nodes, block, directed, text_keys);
        let expected = unlimited(&text, block, &input, 1);
        let m = Machine {
            cores: threads(1),
            ..machine()
        };
        let path = dir.join(format!("{}-{case}.eg", std::process::id()));
        // The build within `budget` with its `k`-th reservation refused: the bytes it
        // spilled, or its error; the budget its checkpoint named, when that refused the
        // build; and whether the build asked for a `k`-th reservation. The build wrote
        // the graph of a build with no limit, or no graph, and the ledger is back at
        // its start.
        let attempt = |budget: u64, k: u64| {
            let what = format!("case {case}, {budget} bytes, reservation {k}");
            let root = planner::process_ledger(budget, Pages::HEAP).unwrap();
            let baseline = root.used();
            let plan = planner::build(&input, &m, &request(budget, forced(&m))).unwrap();
            let (plan, claim) = plan.admit(&root).unwrap();
            let failing = Failing::new(claim, k);
            let memory = failing.memory();
            let reader = open_with_chunk(MemorySource::new(&text[..]), &text_options(&text), block);
            let checkpoint = planner::Checkpoint::new(&plan, &memory, &Silent);
            let built = par::with_threads(threads(1), || {
                build(
                    &reader.unwrap(),
                    plan.options(),
                    &memory,
                    &MemoryScratch,
                    FileSink::create(&path).unwrap(),
                    &checkpoint,
                )
                .and_then(|unfinished| unfinished.commit(Provenance::default()))
                .map(|(_, report)| report.spilled_bytes)
            })
            .unwrap();
            // A dictionary that failed on its budget is planned again, and refused there.
            let named = checkpoint
                .refusal()
                .map(|r| r.shortfall.as_ref().unwrap().needs_bytes);
            drop(memory);
            let refused = failing.hook.failed();
            drop(failing);
            assert_eq!(root.used(), baseline, "{what}");
            let written = FileSource::open(&path).unwrap();
            match &built {
                Ok(_) => {
                    let bytes = written.as_slice().map_or_else(
                        || {
                            let mut bytes = vec![0; written.len() as usize];
                            written.read_at(0, &mut bytes).unwrap();
                            bytes
                        },
                        <[u8]>::to_vec,
                    );
                    assert_eq!(bytes, expected, "{what}");
                    let report = verify(&written, Depth::Deep, &Memory::unlimited()).unwrap();
                    assert!(report.is_intact() && named.is_none(), "{what}");
                }
                Err(e) => {
                    let typed = matches!(
                        e,
                        BuildError::Budget(_) | BuildError::Memory(MemoryError::Budget(_))
                    );
                    assert!(typed || named.is_some(), "{what}: {e:?}");
                    assert!(
                        Container::open(written).is_err(),
                        "{what}: a graph was written"
                    );
                }
            }
            (built, named, refused)
        };
        // A budget that holds every item, or the least the build completes in. The
        // least it is admitted in is not that budget: a checkpoint that refuses the
        // build names the budget that goes on (P-22), at most once each.
        let mut budget = if spill {
            admitted_least(&input, 1)
        } else {
            1 << 30
        };
        let mut checkpoints = 0;
        let spilled = loop {
            match attempt(budget, u64::MAX) {
                (Ok(spilled), ..) => break spilled,
                (Err(e), Some(named), _) if named > budget && checkpoints < 3 => {
                    assert!(spill, "case {case} at {budget}: {e:?}");
                    budget = named;
                    checkpoints += 1;
                }
                (Err(e), named, _) => panic!("case {case} at {budget}: {e:?}, named {named:?}"),
            }
        };
        assert_eq!(spilled > 0, spill, "case {case} at {budget}: {spilled}");
        for k in 1.. {
            let (built, _, refused) = attempt(budget, k);
            // The build asked for fewer reservations: none was refused, so it is the
            // build that completes in this budget.
            if !refused {
                assert!(
                    built.is_ok(),
                    "case {case} at {budget}: {built:?} with no reservation refused"
                );
                break;
            }
            match built {
                Ok(_) => went_on += 1,
                Err(_) => failed += 1,
            }
        }
        let _ = std::fs::remove_file(&path);
    }
    assert!(
        failed > 100 && went_on > 0,
        "{failed} failed, {went_on} went on"
    );
}

/// The estimate of a read's result is what the read builds, not its budget (P-9): a
/// build whose items all fit in memory holds the same bytes at a budget of 1 GiB and at
/// 16 times that, and its plans count the same bytes for it at both, below either
/// ledger; the peak is never above the estimate. On inputs of text and of integer
/// identifiers, undirected and with an in-adjacency, on 1 thread and on 4.
#[test]
fn the_estimate_of_a_build_is_what_it_builds_not_its_budget() {
    for (rows, nodes, directed, cores) in [
        (30_000, 2_000, false, 1),
        (30_000, 2_000, true, 4),
        (200_000, 150_000, true, 4),
        (200_000, 150_000, false, 2),
    ] {
        let what = format!("{rows} rows of {nodes} nodes, directed: {directed}, {cores} threads");
        let (text, input) = build_input(rows, nodes, 1 << 16, directed);
        let at = |budget: u64| {
            let (built, peak, estimate) =
                measured(&text, 1 << 16, &input, cores.into(), budget, &|_| {}, false);
            assert!(matches!(built, Built::Done(_)), "{what} at {budget}");
            (peak, estimate)
        };
        let (small, large) = (1 << 30, 1 << 34);
        let (peak, estimate) = at(small);
        assert!(peak <= estimate, "{what}: {peak} above {estimate}");
        assert_eq!(at(large), (peak, estimate), "{what}");
        let ledger = everygraph_core::ledger_within(small, cores, FileBytes::NONE);
        assert!(estimate < ledger, "{what}: {estimate} of {ledger}");
    }
}

/// The ways forward of a build refused before any work (P-13, P-14), on each side of
/// every rule: one way when the build is on one thread, or when the least on one thread
/// is above the budget and rounds to the least on all; else one thread first, with its
/// budget when the budget given is below it, and the least for all the threads when the
/// machine has it; a machine with the least on one thread when this one has less. The
/// refusal names the largest holders of the largest stage of the build on its threads.
/// A budget that holds the least on fewer threads than asked is a refusal only when the
/// threads are forced: otherwise the build takes the most threads that fit.
#[test]
fn a_build_refused_before_any_work_offers_one_thread_its_threads_or_a_machine() {
    use planner::{Breakdown, Change, StillNeeds, Way, WayNote};

    let plan = |input: &BuildInput, cores: usize, budget: u64, force: Option<usize>| {
        let m = Machine {
            cores: threads(cores),
            ..machine()
        };
        let force = Force {
            threads: force.map(threads),
            ..Force::default()
        };
        planner::build(input, &m, &request(budget, force)).unwrap()
    };
    let refused = |input: &BuildInput, cores: usize, budget: u64, total: Option<u64>| {
        let m = Machine {
            cores: threads(cores),
            memory: total.map(|t| SystemMemory::new(t, t, None, None)),
            ..machine()
        };
        let force = Force {
            threads: Some(threads(cores)),
            ..Force::default()
        };
        let plan = planner::build(input, &m, &request(budget, force)).unwrap();
        plan.refusal().expect("a plan that does not fit").clone()
    };
    let needs = |r: &Refusal| r.shortfall.as_ref().unwrap().needs_bytes;
    let budget = |bytes: u64, note: WayNote, then: StillNeeds| Way {
        change: Change::Budget {
            memory: Some(bytes),
            threads: None,
        },
        note,
        then,
        needs_bytes: Some(bytes),
    };
    let on_one = |memory: Option<u64>, least: u64, note: WayNote| Way {
        change: Change::Budget {
            memory,
            threads: Some(NonZeroUsize::MIN),
        },
        note,
        then: StillNeeds::PerNode,
        needs_bytes: Some(least),
    };

    // An input whose least on one thread and on four round apart.
    let (_, input) = build_input(30_000, 2_000, 1 << 16, false);
    let (least, all) = (
        needs(&refused(&input, 1, 1, None)),
        needs(&refused(&input, 4, 1, None)),
    );
    assert!(planner::rounded(least) < planner::rounded(all));
    let for_all = budget(all, WayNote::LeastForAll(4), StillNeeds::Nothing);
    let below = on_one(Some(least), least, WayNote::Least(Some(1)));
    let within = on_one(None, least, WayNote::LeastOnOne(least));
    // Not forced, the threads fall to the most that fit: none below the least on one
    // thread, one at that least, and all four at the least for all of them.
    assert_eq!(
        plan(&input, 4, least - 1, None).refusal(),
        plan(&input, 4, least - 1, Some(4)).refusal()
    );
    for (given, most) in [(least, 1), (all - 1, 3), (all, 4)] {
        let fits = plan(&input, 4, given, None);
        assert!(fits.fits(), "{given}");
        let t = fits.threads().get();
        assert!(
            t >= most && (t == 4 || !plan(&input, 4, given, Some(t + 1)).fits()),
            "{given}: {t}"
        );
    }
    // On one thread: its least, the one way.
    let one = refused(&input, 1, least - 1, None);
    let alone = budget(least, WayNote::Least(Some(1)), StillNeeds::PerNode);
    assert_eq!(one.ways_forward, [alone]);
    for (given, total, ways) in [
        (1, None, vec![below.clone(), for_all.clone()]),
        (least - 1, None, vec![below.clone(), for_all.clone()]),
        (least, None, vec![within.clone(), for_all.clone()]),
        (all - 1, None, vec![within.clone(), for_all.clone()]),
        // The machine has the least for all the threads, or only that on one.
        (1, Some(all), vec![below.clone(), for_all.clone()]),
        (1, Some(all - 1), vec![below.clone()]),
        (least, Some(all - 1), vec![within.clone()]),
        (1, Some(least), vec![below.clone()]),
    ] {
        let r = refused(&input, 4, given, total);
        assert_eq!(r.ways_forward, ways, "{given} of {total:?}");
        assert_eq!(r.when, planner::RefusedAt::Before);
        let shortfall = r.shortfall.as_ref().unwrap();
        assert_eq!(
            (
                shortfall.needs_bytes,
                shortfall.threads,
                shortfall.budget_bytes
            ),
            (all, 4, given)
        );
        assert_eq!(
            shortfall.smallest_budget_bytes, None,
            "a build has no bound"
        );
        assert!(!shortfall.beyond_machine, "{given} of {total:?}");
        assert_eq!(r.machine_memory_bytes, total);
    }
    // A machine with less than the least on one thread: no budget on it is enough.
    let beyond = refused(&input, 4, 1, Some(least - 1));
    let larger = Way {
        change: Change::Machine(least),
        note: WayNote::None,
        then: StillNeeds::Nothing,
        needs_bytes: Some(least),
    };
    assert_eq!(beyond.ways_forward, [larger]);
    assert!(beyond.shortfall.as_ref().unwrap().beyond_machine);

    // The parts are the two largest holders of the stage that is the peak of the build
    // on its threads, and the memory outside the ledger.
    let m4 = Machine {
        cores: threads(4),
        ..machine()
    };
    let fits = planner::build(&input, &m4, &request(all, Force::default())).unwrap();
    assert!(fits.fits() && fits.peak_bytes() == all);
    let peak = fits.stages().iter().find(|s| s.bytes == all).unwrap();
    let (outside, ledger) = peak.holders.split_last().unwrap();
    let mut by_size: Vec<&planner::PlanHolder> = ledger.iter().collect();
    by_size.sort_by_key(|h| std::cmp::Reverse(h.planned()));
    let expected: Vec<(&str, u64)> = by_size[..2]
        .iter()
        .chain([&outside])
        .map(|h| (h.name, h.planned()))
        .collect();
    let Some(Breakdown::Holders(parts)) = &refused(&input, 4, 1, None).shortfall.unwrap().parts
    else {
        panic!("a build's refusal names holders");
    };
    let named: Vec<(&str, u64)> = parts.iter().map(|p| (p.name, p.bytes)).collect();
    assert_eq!(named, expected);
    // Another stage of the build has other holders: the stage matters.
    let others = fits.stages().iter().filter(|s| s.bytes != all);
    assert!(others.clone().count() > 0);
    for stage in others {
        let top = stage
            .holders
            .iter()
            .max_by_key(|h| h.planned())
            .map(|h| (h.name, h.planned()));
        assert_ne!(top, Some(named[0]), "{}", stage.name);
    }

    // An input of many more rows and identifiers: the least on one thread and on two
    // round to one budget. Above the budget, one way, on the build's threads; within
    // it, one thread is the way, and the least for both.
    let mut large = input.clone();
    large.sample.rows *= 40_000;
    large.sample.blocks *= 40_000;
    large.sample.nodes *= 40_000;
    let (least, all) = (
        needs(&refused(&large, 1, 1, None)),
        needs(&refused(&large, 2, 1, None)),
    );
    assert!(least < all && planner::rounded(least) == planner::rounded(all));
    let together = budget(all, WayNote::Least(Some(2)), StillNeeds::PerNode);
    let for_both = budget(all, WayNote::LeastForAll(2), StillNeeds::Nothing);
    let within = on_one(None, least, WayNote::LeastOnOne(least));
    for (given, ways) in [
        (1, vec![together.clone()]),
        (least - 1, vec![together.clone()]),
        (least, vec![within.clone(), for_both.clone()]),
        (all - 1, vec![within.clone(), for_both.clone()]),
    ] {
        assert_eq!(
            refused(&large, 2, given, None).ways_forward,
            ways,
            "{given}"
        );
    }
}

/// The plan document of a build (§ 3.6), figure by figure against what the plan holds.
/// The rows and the identifiers say how they are known: exact for a sample that is the
/// whole input, sampled with a range for more blocks, a model's guess with no range for
/// rows that were not read (no identifier sampled). The regime is `in_memory` when every
/// item stays in the ledger, with no scratch; else `on_disk`, with the items the ledger
/// does not hold as scratch, and the ratio of the items to the budget either way. The
/// parameters are typed, the phases the job keeps are marked, and the plan of a read
/// that its graph file serves keeps every phase, in one stage, with exact figures.
#[test]
fn the_document_of_a_build_says_its_sample_its_regime_and_its_kept_phases() {
    use everygraph_ingest::build::{BuildPhase, DirectedFrom, ITEMS, resident_bytes};
    use everygraph_ingest::hooks::open_with_chunk;

    let (text, input) = build_input(200_000, 150_000, 1 << 16, true);
    let reader =
        open_with_chunk(MemorySource::new(&text[..]), &text_options(&text), 1 << 16).unwrap();
    let site = |kept: &'static [BuildPhase]| planner::BuildSite {
        python: "eg.read(\"e.txt\")",
        command: "everygraph ingest e.txt",
        input: std::path::Path::new("e.txt"),
        input_bytes: text.len() as u64,
        layout: reader.layout(),
        kept,
        directed_from: DirectedFrom::Caller,
        scratch: std::path::Path::new("."),
        scratch_from: Origin::Default,
        scratch_storage: None,
        output: None,
        output_storage: None,
    };
    let m = Machine {
        cores: threads(2),
        ..machine()
    };
    let planned = |input: &BuildInput, budget: u64| {
        planner::build(input, &m, &request(budget, forced(&m))).unwrap()
    };
    let document = |plan: &planner::BuildPlan, kept| json(&plan.to_json(&site(kept)));
    let figure = |value: f64, low: f64, high: f64, basis: &str| serde_json::json!({"value": value, "low": low, "high": high, "basis": basis});
    let no_bound = u64::MAX as f64;

    // How the rows and the identifiers are known.
    for (rows, distinct, blocks, of_rows, of_ids, basis) in [
        (
            0,
            0,
            1,
            figure(0.0, 0.0, 0.0, "exact"),
            figure(0.0, 0.0, 0.0, "sampled"),
            "sampled",
        ),
        (
            1000,
            0,
            4,
            figure(1000.0, 0.0, no_bound, "model"),
            figure(1000.0, 0.0, no_bound, "model"),
            "model",
        ),
        (
            1000,
            100,
            1,
            figure(1000.0, 1000.0, 1000.0, "exact"),
            figure(100.0, 100.0, 2000.0, "sampled"),
            "sampled",
        ),
        (
            1000,
            100,
            3,
            figure(1000.0, 700.0, 1300.0, "sampled"),
            figure(300.0, 100.0, 2000.0, "sampled"),
            "sampled",
        ),
        (
            1000,
            900,
            3,
            figure(1000.0, 700.0, 1300.0, "sampled"),
            figure(2000.0, 900.0, 2000.0, "sampled"),
            "sampled",
        ),
    ] {
        let mut sampled = input.clone();
        (
            sampled.sample.rows,
            sampled.sample.distinct,
            sampled.sample.blocks,
        ) = (rows, distinct, blocks);
        let doc = document(&planned(&sampled, 1 << 30), &[]);
        let what = format!("{rows} rows, {distinct} identifiers, {blocks} blocks");
        let number = |v: &Value| v.as_f64().unwrap();
        for (got, expected) in [
            (&doc["input"]["rows"], &of_rows),
            (&doc["detected"]["ids"]["distinct"], &of_ids),
        ] {
            for key in ["value", "low", "high"] {
                assert_eq!(number(&got[key]), number(&expected[key]), "{what}: {got}");
            }
            assert_eq!(got["basis"], expected["basis"], "{what}: {got}");
        }
        for e in ["peak_memory_bytes", "scratch_bytes", "output_bytes"] {
            assert_eq!(doc["estimate"][e]["basis"], basis, "{what}");
        }
        // An input that was not read claims no range for what it writes.
        let scratch = &doc["estimate"]["scratch_bytes"];
        let output = &doc["estimate"]["output_bytes"];
        assert_eq!(
            scratch["high"] == u64::MAX,
            basis == "model",
            "{what}: {scratch}"
        );
        assert_eq!(
            output["high"] == u64::MAX,
            basis == "model",
            "{what}: {output}"
        );
        assert_eq!(
            output["low"] == 0,
            basis == "model" || rows == 0,
            "{what}: {output}"
        );
    }

    // In memory at a large budget; on disk at the least a build of a hundred times the
    // rows is admitted in.
    let mut many = input.clone();
    many.sample.rows *= 100;
    many.sample.blocks *= 100;
    let mut regimes = Vec::new();
    for (input, budget) in [(&input, 1 << 30), (&many, admitted_least(&many, 2))] {
        let plan = planned(input, budget);
        assert!(plan.fits());
        let doc = document(&plan, &[BuildPhase::Reading]);
        let regime = &doc["regime"];
        let working = regime["working_bytes"].as_u64().unwrap();
        assert!(working > 0);
        // The items the ledger holds, by the build's rule, beside the other holders of
        // the stages that hold items.
        let ledger = everygraph_core::ledger_within(budget, 2, FileBytes::NONE);
        let others = plan
            .stages()
            .iter()
            .filter(|s| s.holders.iter().any(|h| h.name == ITEMS))
            .map(|s| {
                let (_, in_ledger) = s.holders.split_last().unwrap();
                let others = in_ledger.iter().filter(|h| h.name != ITEMS);
                others.map(planner::PlanHolder::planned).sum::<u64>()
            })
            .max()
            .unwrap();
        let resident = resident_bytes(ledger - others);
        let scratch = working.saturating_sub(resident);
        let in_memory = working <= resident;
        let name = if in_memory { "in_memory" } else { "on_disk" };
        let because = if in_memory { "build_fits" } else { "ratio" };
        assert_eq!(
            (&regime["name"], &regime["because"]["code"]),
            (&name.into(), &because.into())
        );
        assert_eq!(doc["estimate"]["scratch_bytes"]["value"], scratch, "{doc}");
        assert_eq!(doc["estimate"]["scratch_bytes"]["high"], working, "{doc}");
        let ratio = regime["ratio"].as_f64().unwrap();
        assert!(
            (ratio * budget as f64 - working as f64).abs() < 1.0,
            "{ratio}"
        );

        // The phases the job keeps are marked; each says the regime.
        let phases: Vec<(&str, bool, &str)> = doc["phases"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| {
                let text = |key: &str| p[key].as_str().unwrap();
                (text("name"), p["kept"].as_bool().unwrap(), text("regime"))
            })
            .collect();
        let names = ["reading", "identifiers", "building", "checking"];
        let expected: Vec<(&str, bool, &str)> =
            names.iter().map(|&p| (p, p == "reading", name)).collect();
        assert_eq!(phases, expected);
        // The parameters are typed: a flag is a boolean.
        assert_eq!(doc["parameters"]["directed"], true);
        regimes.push(name);
    }
    assert_eq!(regimes, ["in_memory", "on_disk"]);
    // On disk below 1×, at every budget from the least to the one in memory, the reason
    // says what the rest of the build leaves for the items (E17 of
    // `design/preview/explain.md`): what the build's rule gives them of the ledger less
    // the other holders of the stages that hold items, never 0 B.
    let least = admitted_least(&many, 2);
    let mut below = 0;
    // Refused budgets too, of the small input below its least: there the other holders
    // take the budget, and the items may get nothing.
    let small = admitted_least(&input, 2);
    let refused = [small / 8, small / 4, small / 2, small - 1].map(|b| (&input, b));
    let sweep = (0..64).map(|i| (&many, least + least * i / 8));
    for (input, budget) in refused.into_iter().chain(sweep) {
        let plan = planned(input, budget);
        let doc = document(&plan, &[BuildPhase::Reading]);
        let regime = &doc["regime"];
        let working = regime["working_bytes"].as_u64().unwrap();
        let others = plan
            .stages()
            .iter()
            .filter(|s| s.holders.iter().any(|h| h.name == ITEMS))
            .map(|s| {
                let (_, in_ledger) = s.holders.split_last().unwrap();
                let others = in_ledger.iter().filter(|h| h.name != ITEMS);
                others.map(planner::PlanHolder::planned).sum::<u64>()
            })
            .max()
            .unwrap();
        let room =
            everygraph_core::ledger_within(budget, 2, FileBytes::NONE).saturating_sub(others);
        let resident = resident_bytes(room);
        let on_disk = regime["name"] == "on_disk";
        let left = (on_disk && working < budget && resident > 0).then_some(resident);
        assert_eq!(regime["because"]["bytes"].as_u64(), left, "{doc}");
        // What the items may hold is less than the items: they are on disk for that.
        assert!(left.is_none_or(|l| l < working), "{doc}");
        below += u32::from(left.is_some());
    }
    assert!(below > 0, "no build on disk below 1×");
    let (_, undirected) = build_input(1_000, 100, 1 << 16, false);
    let doc = document(&planned(&undirected, 1 << 30), &[]);
    assert_eq!(doc["parameters"]["directed"], false);

    // A read that its graph file serves, from a plan that its budget refused: one stage,
    // the opening, every phase kept, and exact figures.
    let refused = planned(&input, 1 << 20);
    assert!(!refused.fits());
    let (held, output) = (123_456, 7_654_321);
    let served = refused.served(held, output);
    assert!(served.fits() && served.refusal().is_none());
    assert_eq!(served.run_bytes(), held);
    let stages: Vec<&str> = served.stages().iter().map(|s| s.name).collect();
    assert_eq!(stages, ["opening"]);
    let doc = document(&served, &[]);
    check_schema("plan:1", &doc);
    let kept: Vec<bool> = doc["phases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["kept"].as_bool().unwrap())
        .collect();
    assert_eq!(kept, [true; 4]);
    let regime = &doc["regime"];
    assert_eq!(
        (&regime["name"], &regime["because"]["code"]),
        (&"in_memory".into(), &"fits".into())
    );
    assert_eq!(
        (regime["working_bytes"].as_u64(), regime["ratio"].as_f64()),
        (Some(0), Some(0.0))
    );
    let exact = |value: u64| serde_json::json!({"value": value, "low": value, "high": value, "basis": "exact"});
    assert_eq!(
        doc["estimate"]["peak_memory_bytes"],
        exact(served.peak_bytes())
    );
    assert_eq!(doc["estimate"]["scratch_bytes"], exact(0));
    assert_eq!(doc["estimate"]["output_bytes"], exact(output));
    assert!(served.peak_bytes() > held && served.peak_bytes() < refused.peak_bytes());
}

/// At a cut, a build on several threads that does not fit also names a budget on one
/// thread, and the build completes at it on one thread. The way passes the checkpoints
/// before the cut (`BuildPlan::first_one`): where the cut needs less on one thread than
/// the admission or the identifiers do, the way is their least, and one byte below it
/// the build on one thread is refused before its cut. A budget is called the smallest
/// on one thread only when the cut binds there; where it rests on the dictionary's working
/// set, or is the budget given at the transposition's cut, it is one that works. The cut
/// binds on the long lists at the end of the input ([`with_late_hubs`]): one hub binds on
/// any number of threads; eight take more on eight threads, which hash a list each, than
/// on one.
#[test]
fn the_way_on_one_thread_at_a_cut_passes_the_checkpoints_before_it() {
    use everygraph_ingest::build::Duplicates;
    use planner::WayNote;

    /// What one byte below the way does on one thread.
    #[derive(Debug, PartialEq)]
    enum Below {
        /// Refused at the same cut, with the way as its smallest budget.
        Cut,
        /// Refused before the cut: before any work, or once the identifiers are read.
        Before,
        Completes,
    }
    /// The random rows and the long lists at their end, the lengths added to the text
    /// identifiers, blocks, threads, and whether the transposition's cut decides.
    #[derive(Clone, Copy, Debug)]
    struct Input {
        rows: u64,
        nodes: u64,
        pad: Option<usize>,
        hubs: (u64, u64),
        block: usize,
        cores: usize,
        transposed: bool,
    }
    let integers = Input {
        rows: 140_000,
        nodes: 40_000,
        pad: None,
        hubs: (1, 400_000),
        block: 4_096,
        cores: 8,
        transposed: false,
    };
    let text = Input {
        nodes: 280_000,
        pad: Some(0),
        ..integers
    };
    for (case, smallest, below) in [
        // The cut binds on one thread too.
        (
            Input {
                nodes: 2_000,
                hubs: (1, 600_000),
                block: 1 << 20,
                cores: 4,
                ..integers
            },
            true,
            Below::Cut,
        ),
        (integers, true, Below::Cut),
        (text, true, Below::Cut),
        // The dictionary's working set binds on one thread: once the identifiers are read,
        // or at the cut. The stages lie near each other there, and each holds less on 32
        // bits: the rows are where the same one binds at both widths.
        (
            Input {
                pad: Some(60),
                hubs: (8, 1_000_000),
                ..text
            },
            false,
            Below::Before,
        ),
        (
            Input {
                pad: Some(30),
                hubs: (8, 750_000),
                ..text
            },
            false,
            Below::Completes,
        ),
        // The budget given at the transposition's cut.
        (
            Input {
                nodes: 2_000,
                transposed: true,
                ..integers
            },
            false,
            Below::Completes,
        ),
    ] {
        let Input {
            block,
            cores,
            transposed,
            ..
        } = case;
        let random = Case {
            rows: case.rows,
            nodes: case.nodes,
            block,
            directed: transposed,
            in_adjacency: transposed,
            names: case.pad.map_or(Names::INTEGERS, |pad| Names::Text {
                long: case.rows,
                pad,
            }),
            shape: InputShape {
                duplicates: if transposed {
                    Duplicates::Collapse
                } else {
                    Duplicates::Events
                },
                ..InputShape::PLAIN
            },
            cores,
        };
        let (text, input) = random.input();
        let (hubs, rows) = case.hubs;
        let text = with_late_hubs(text, hubs, rows, case.pad.is_some());
        let input = input_of(&text, block, input.options);
        let what = format!("{case:?}");
        // From the least the build is admitted in, the budgets its checkpoints name up
        // to the first exact refusal that names one thread apart.
        let mut budget = admitted_least(&input, cores);
        let named = loop {
            match gated(&text, block, &input, cores, budget) {
                Built::AtCut(named) if !named.exact || named.one.is_none() => {
                    assert!(named.needs > budget, "{what}: {named:?}");
                    budget = named.needs;
                }
                Built::AtCut(named) => break named,
                other => panic!("{what} at {budget}: {other:?}"),
            }
        };
        let one = named.one.expect("a way on one thread");
        assert!(!named.identifiers, "{what}: {named:?}");
        let note = if smallest {
            WayNote::SmallestOnOne(one)
        } else {
            WayNote::WorksOnOne(one)
        };
        assert_eq!(named.one_note, Some(note), "{what}");
        assert!(admitted_least(&input, 1) <= one && one <= budget, "{what}");
        let on_one = |budget| gated(&text, block, &input, 1, budget);
        assert!(matches!(on_one(one), Built::Done(_)), "{what}");
        let under = match on_one(one - 1) {
            Built::Done(_) => Below::Completes,
            Built::Before => Below::Before,
            Built::AtCut(n) if n.identifiers => Below::Before,
            Built::AtCut(n) if n.exact && n.needs == one && n.one.is_none() => Below::Cut,
            other => panic!("{what} at {}: {other:?}", one - 1),
        };
        assert_eq!(under, below, "{what}");
    }
}
