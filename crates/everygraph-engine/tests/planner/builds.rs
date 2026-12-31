use everygraph_ingest::build::Resources;

use super::*;

// ---- Builds -------------------------------------------------------------------------

/// Where a build runs: the most threads it is asked for, and whether its arrays hold whole pages, as those of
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

    /// [`Host::both`]; at tier `pr` one of the two, the other for the next `turn`, so that
    /// a test that counts its cases still builds with and without pages.
    fn in_turn(cores: usize, turn: usize) -> Vec<Self> {
        let both = Self::both(cores);
        match tier() {
            TestTier::Pr => vec![both[turn % 2]],
            _ => both.to_vec(),
        }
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
    /// Two types of node, which a header names: integers from 0, and text, `n<i>`.
    Types,
    /// Integers from 0, each row with the types of its ends, of this many: a node of each type may
    /// have one number.
    TypesOfRows(u64),
    /// Integers of 64 bits with nothing in common, half of them negative; with `types` above 0,
    /// each row has the types of its ends, of this many.
    Wide { types: u64 },
}

impl Names {
    pub(super) const INTEGERS: Self = Self::Integers { from: 0 };
    pub(super) const TEXT: Self = Self::Text { long: 0, pad: 0 };
}

/// What an input stores beside its pairs, and how its rows fall.
#[derive(Clone, Copy, Debug)]
pub(super) struct InputShape {
    /// A weight and a time column, named in a header.
    pub(super) weight: bool,
    pub(super) time: bool,
    pub(super) duplicates: everygraph_ingest::build::Duplicates,
    /// The rows start at one of 8 nodes, whose out-lists are long; or end at node 0,
    /// whose in-list is long.
    pub(super) hubs: Option<Hubs>,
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
pub(super) enum Hubs {
    Out,
    In,
}

/// How the text of an input is read: a header, when it starts with one, names the
/// weight and time columns read, or two types of node.
pub(super) fn text_options(text: &[u8]) -> everygraph_ingest::text::TextOptions {
    use everygraph_ingest::text::{Header, TextOptions};
    let header = text.split(|&b| b == b'\n').next().unwrap_or_default();
    let has_types = header.starts_with(b"user film");
    if !has_types && !header.starts_with(b"source") {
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
        node_types: has_types.then(|| ["user", "film"].map(str::to_owned)),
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
        let has_types = matches!(self.names, Names::Types);
        let types_of_rows = match self.names {
            Names::TypesOfRows(types) | Names::Wide { types } => types,
            _ => 0,
        };
        if shape.weight || shape.time || has_types || types_of_rows > 0 {
            text.extend_from_slice(match self.names {
                Names::Types => b"user film",
                _ if types_of_rows > 0 => b"source_type source target_type target",
                _ => b"source target",
            });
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
                Names::Types => format!("{s} n{t}"),
                Names::TypesOfRows(types) => {
                    let type_of = |node: u64| node * 7 % types;
                    format!("type{} {s} type{} {t}", type_of(s), type_of(t + row))
                }
                Names::Wide { types } => {
                    let [from, to] = [s, t].map(|node| mixed(node).cast_signed());
                    match types {
                        0 => format!("{from} {to}"),
                        _ => format!("type{} {from} type{} {to}", s % types, t % types),
                    }
                }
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
            options.ids.kind = Some(KeyKind::Bytes);
        }
        let input = input_of(&text, self.block, options);
        (text, input)
    }
}

/// 64 bits that follow from `x` and from no other number.
pub(super) fn mixed(x: u64) -> u64 {
    (x + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15).rotate_left(29)
}

/// The input the planner reads of `text`, read in blocks of `block` bytes, built with
/// `options`.
pub(super) fn input_of(
    text: &[u8],
    block: usize,
    options: everygraph_ingest::build::BuildOptions,
) -> BuildInput {
    use everygraph_ingest::build::{Sample, Silent};
    use everygraph_ingest::hooks::open_with_chunk;
    let reader = open_with_chunk(MemorySource::new(text), &text_options(text), block).unwrap();
    BuildInput {
        sample: Sample::within(&reader, &Memory::unlimited(), &Silent)
            .unwrap()
            .unwrap(),
        options,
    }
}

/// How the identifiers of a random input are named: integers from 0, from far above it
/// or from at or above 2^32, with a last one at 5,000,000,000, or spread 2 to 5,000
/// apart; text, with long names first; two types of node, or those that the rows give.
fn names() -> impl Strategy<Value = Names> {
    prop_oneof![
        3 => Just(Names::INTEGERS),
        1 => (1_u64 << 30..1 << 40).prop_map(|from| Names::Integers { from }),
        1 => Just(Names::Tail),
        2 => prop_oneof![2_u64..64, 64_u64..5_000].prop_map(|step| Names::Spread { step }),
        3 => Just(Names::TEXT),
        1 => (1_u64..5_000, 50_usize..600).prop_map(|(long, pad)| Names::Text { long, pad }),
        2 => Just(Names::Types),
        2 => (1_u64..65).prop_map(Names::TypesOfRows),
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
/// binds. A build reads its rows once for each type that they give, and from its least budget it
/// may be refused once for each: the more rows, the fewer types, so that a case reads 25,000,000
/// rows or so for them, as the largest inputs without types do.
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
                let names = match names {
                    Names::TypesOfRows(types) => {
                        Names::TypesOfRows(types.min((25_000_000 / rows).isqrt()))
                    }
                    names => names,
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
    /// The smallest budget it names, on one thread.
    needs: u64,
    /// Whether that budget is the exact smallest (`smallest_budget_bytes`).
    exact: bool,
    /// What it names as enough, whatever the lists that it has not counted, once the identifiers
    /// of its last type of node are read (`cause.at_most_bytes`).
    enough: Option<u64>,
    /// The budget it names for all the threads asked, when it names one apart.
    all: Option<u64>,
    /// Whether the build was planned again with what holds whatever its identifiers, its
    /// dictionary having failed on its budget ([`How::replanning`]).
    replanned: bool,
    /// Whether the build was refused at the cut of its transposition.
    transposed: bool,
    /// The last set of its dictionary whose identifiers it read: each type of node has one.
    set: usize,
}

/// The checkpoint that refused a build, in the order that a build comes to them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum At {
    /// Once its identifiers are read, those of each type of node in turn: it names a budget that
    /// reaches its cut, or those of a later type.
    Identifiers,
    /// Once its dictionary failed on its budget, the identifiers read: planned again with
    /// what holds whatever they are. Identifiers chosen against the hash end here, and
    /// others only where they fall beyond a bound of the plan.
    Replanned,
    /// Its cut, where the pairs of the in-adjacency that follows are not counted: it names
    /// what the out-adjacency needs.
    OutAdjacency,
    /// Its cut, where all that it holds from there is counted: it names the exact smallest
    /// budget.
    Counted,
    /// The cut of its transposition, once its out-adjacency is written: exact too.
    Transposed,
}

impl Named {
    /// The checkpoint that made this refusal.
    fn at(&self) -> At {
        match self {
            Self {
                replanned: true, ..
            } => At::Replanned,
            Self {
                identifiers: true, ..
            } => At::Identifiers,
            Self { exact: false, .. } => At::OutAdjacency,
            Self {
                transposed: true, ..
            } => At::Transposed,
            _ => At::Counted,
        }
    }
}

/// The progress of a build that, each time the build's claim is lowered at a
/// checkpoint, to what the last plan counts ahead, gives all the process's ledger has left
/// to another call: the build then has only the plan of what it counted. A ledger without
/// a limit holds every call. Once the identifiers of a set are read it also calls `at_read` with
/// them, and at the cut `at_cut` with what was counted.
struct Rival<'a> {
    checkpoint: &'a planner::Checkpoint<'a>,
    root: &'a Arc<Budget>,
    at_read: &'a (dyn Fn(&everygraph_ingest::build::Identifiers<'_>) + Sync),
    at_cut: &'a (dyn Fn(&everygraph_ingest::build::Cut<'_>) + Sync),
    others: [OnceLock<Budget>; 2],
    /// The last set of the dictionary whose identifiers were read.
    set: AtomicUsize,
}

impl Rival<'_> {
    /// Another call takes what the ledger has left after checkpoint `at`, where the build's
    /// claim was `lowered` or stays whole.
    fn take(&self, at: usize, lowered: bool) {
        if self.root.limit() == u64::MAX {
            return;
        }
        if lowered {
            let before = self.others[0].get().map_or(0, Budget::limit);
            let claimed = self.root.used() - before;
            assert_eq!(claimed, self.checkpoint.last().ahead_bytes(), "at {at}");
        }
        let left = self.root.available();
        let other = Budget::within(self.root, left, left).expect("what the ledger has left");
        assert!(self.others[at].set(other).is_ok(), "one checkpoint {at}");
    }
}

impl everygraph_ingest::build::Progress for Rival<'_> {
    fn identifiers(
        &self,
        read: &everygraph_ingest::build::Identifiers<'_>,
    ) -> Result<NonZeroUsize, InsufficientBudget> {
        self.set.store(read.set(), Ordering::Relaxed);
        (self.at_read)(read);
        self.checkpoint.identifiers(read)
    }

    fn checkpoint(
        &self,
        cut: &everygraph_ingest::build::Cut<'_>,
    ) -> Result<
        (Resources, everygraph_ingest::build::MappedRows),
        everygraph_ingest::build::BuildError,
    > {
        (self.at_cut)(cut);
        let goes_on = self.checkpoint.checkpoint(cut)?;
        // Until the cut of an in-adjacency that follows the build keeps its claim.
        self.take(0, !cut.in_adjacency());
        Ok(goes_on)
    }

    fn transposition(
        &self,
        cut: &everygraph_ingest::build::Transposition<'_>,
    ) -> Result<Resources, InsufficientBudget> {
        let goes_on = self.checkpoint.transposition(cut)?;
        self.take(1, true);
        Ok(goes_on)
    }
}

/// How a build runs ([`measured`]).
struct How<'a> {
    host: Host,
    /// Its budget; none where the system reports no memory figure, and it takes what it
    /// finds that it needs.
    budget: Option<u64>,
    /// Called once the identifiers of a set are read, and at the cut ([`Rival`]).
    at_read: &'a (dyn Fn(&everygraph_ingest::build::Identifiers<'_>) + Sync),
    at_cut: &'a (dyn Fn(&everygraph_ingest::build::Cut<'_>) + Sync),
    /// Whether its dictionary may fail on its budget once the identifiers are read, for they
    /// may be chosen against its hash: the build is then planned again
    /// ([`Named::replanned`]).
    replanning: bool,
}

impl How<'_> {
    fn within(host: impl Into<Host>, budget: u64) -> Self {
        Self {
            host: host.into(),
            budget: Some(budget),
            at_read: &|_| {},
            at_cut: &|_| {},
            replanning: false,
        }
    }
}

/// The build of `text`, read in blocks of `block` bytes, as `input` on `host` within
/// `budget` ([`Built`]).
fn gated(
    text: &[u8],
    block: usize,
    input: &BuildInput,
    host: impl Into<Host>,
    budget: u64,
) -> Built {
    measured(text, block, input, &How::within(host, budget)).built
}

/// A build that ran ([`measured`]).
struct Ran {
    built: Built,
    /// The two figures a read's result compares (P-9): the most the build's own budget
    /// held, and what its plans counted for that budget.
    peak: u64,
    estimate: u64,
    /// The threads and the budget it ended on, and the budget that its last plan says all
    /// the threads asked need, when they are more.
    threads: usize,
    budget: u64,
    all_need: Option<u64>,
}

/// The build of `text`, read in blocks of `block` bytes, as `input` and as `how` says, with
/// what it ran on. Its driver has one thread, as on every surface: its parts make their own
/// pools.
fn measured(text: &[u8], block: usize, input: &BuildInput, how: &How<'_>) -> Ran {
    use everygraph_ingest::build::{Silent, build};
    use everygraph_ingest::hooks::open_with_chunk;
    use everygraph_ingest::ids::MemoryScratch;
    let (host, m) = (how.host, how.host.machine());
    let asked = how.budget.map(|bytes| request(bytes, Force::default()));
    let plan = planner::build(input, &m, &asked.unwrap_or_default()).unwrap();
    let budget = how.budget.unwrap_or(u64::MAX);
    if !plan.fits() {
        return Ran {
            built: Built::Before,
            peak: 0,
            estimate: 0,
            threads: 0,
            budget: 0,
            all_need: None,
        };
    }
    let root = planner::process_ledger(budget, host.pages()).unwrap();
    let (plan, claim) = plan.admit(&root).unwrap();
    let memory = Memory::from(Arc::clone(&claim));
    let reader = open_with_chunk(MemorySource::new(text), &text_options(text), block);
    let checkpoint = planner::Checkpoint::new(&plan, &claim, &Silent);
    let rival = Rival {
        checkpoint: &checkpoint,
        root: &root,
        at_read: how.at_read,
        at_cut: how.at_cut,
        others: [OnceLock::new(), OnceLock::new()],
        set: AtomicUsize::new(0),
    };
    let built = par::with_threads(threads(1), || {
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
        how.replanning || !checkpoint.replanned(),
        "at {budget}: the dictionary failed on its budget once the identifiers were read"
    );
    // What the plans of the checkpoints count for the build's own budget is what the
    // peak of that budget measures (P-9): never below it, and within the budget.
    let (estimate, peak) = (checkpoint.run_bytes(), claim.peak());
    assert!(
        peak <= estimate && estimate <= claim.limit(),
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
            let mut ways = refusal.ways_forward.iter();
            let all = ways.find(|w| matches!(w.note, WayNote::LeastForAll(_) | WayNote::ForAll(_)));
            let identifiers = checkpoint.identified().is_some_and(|p| !p.fits());
            Built::AtCut(Named {
                identifiers,
                needs,
                exact,
                enough: doc["cause"]["at_most_bytes"].as_u64(),
                all: all.map(|w| w.needs_bytes.unwrap()),
                replanned: checkpoint.replanned(),
                transposed: checkpoint.transposed().is_some(),
                set: rival.set.into_inner(),
            })
        }
        (Err(e), None) if rival.others[0].get().is_some() => Built::Past(e.to_string()),
        (Err(e), None) => Built::Failed(e.to_string()),
        (Ok(_), Some(refusal)) => panic!("a build that completed was refused: {refusal:?}"),
    };
    Ran {
        built,
        peak,
        estimate,
        threads: checkpoint.last().threads().get(),
        budget: checkpoint.last().budget(),
        all_need: checkpoint.last().all_need(),
    }
}

/// The bytes of the graph of `text` as `input` built on `cores` threads with no limit.
fn unlimited(text: &[u8], block: usize, input: &BuildInput, cores: usize) -> Vec<u8> {
    use everygraph_ingest::build::{Silent, build};
    use everygraph_ingest::hooks::open_with_chunk;
    use everygraph_ingest::ids::MemoryScratch;
    let reader = open_with_chunk(MemorySource::new(text), &text_options(text), block);
    let mut options = input.options;
    options.threads = threads(cores);
    par::with_threads(threads(1), || {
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
    /// the least of the whole build on one thread, and the least on all
    /// its threads when the two round apart (P-14): the plan at the first fits, and the
    /// plan at the second fits on them all. The holders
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
            peak(&needs(&input.sample, &options, 0, m.pages), t) <= budget
        };
        let t = (1..=cores).rev().find(|&t| fits_on(t)).unwrap_or(cores);
        prop_assert_eq!(plan.threads().get(), t);
        let peak = |declared: &everygraph_ingest::build::BuildNeeds| peak(declared, t);
        let ledger = everygraph_core::ledger_within(budget, t, FileBytes::NONE);
        let kept = needs(&input.sample, plan.options(), ledger, m.pages);
        let given_back = needs(&input.sample, plan.options(), 0, m.pages);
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
        prop_assert_eq!(plan.threads_asked().get(), cores);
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
            let at = |w: &planner::Way| {
                let budget = w.needs_bytes.unwrap();
                let every = planner::Change::Budget { memory: Some(budget), threads: None };
                assert_eq!(w.change, every);
                planner::build(&input, &m, &request(budget, Force::default())).unwrap()
            };
            if apart {
                prop_assert_eq!(ways[0].needs_bytes, Some(one));
                let plan = at(&ways[0]);
                prop_assert!(plan.fits() && plan.threads().get() < cores);
                prop_assert_eq!(plan.all_need(), Some(all));
            }
            let way = ways.last().unwrap();
            prop_assert_eq!(way.needs_bytes, Some(all));
            let plan = at(way);
            prop_assert!(plan.fits() && plan.threads().get() == cores);
            prop_assert_eq!(plan.all_need(), None);
        }
    }
}

/// A build whose stages after its cut do not fit at the least its sample allows is refused
/// before any work, also where what it holds until its cut fits, since its cut would
/// refuse it with all its input read. From that least on it is admitted, and holds its
/// budget until its cut decides it: the budget is its peak's value and high end (P-7, as a
/// call admitted to its checkpoint).
#[test]
fn a_build_its_cut_would_refuse_is_refused_before_any_work() {
    // One block, whose index and spill buffers after the cut pass what the counting
    // holds before it.
    let (_, input) = build_input(1_000, 300_000, 4 << 20, false);
    let least = admitted_least(&input, 1);
    let m = Machine {
        cores: threads(1),
        ..machine()
    };
    let at = |budget| planner::build(&input, &m, &request(budget, Force::default())).unwrap();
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
                let plan = planner::build(&input, &m, &request(budget, Force::default())).unwrap();
                assert!(!plan.fits(), "{cores} threads at {budget}");
                let ledger = everygraph_core::ledger_within(budget, cores, FileBytes::NONE);
                let claim = Arc::new(Budget::new(ledger));
                let memory = Memory::from(Arc::clone(&claim));
                let begun = Begun::default();
                let checkpoint = planner::Checkpoint::new(&plan, &claim, &begun);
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
            let plan = planner::build(&input, &one, &request(budget, Force::default()));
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
            let run = Hooked::new(Arc::clone(&claim), hook);
            let memory = run.memory();
            let reader = open_with_chunk(MemorySource::new(&text[..]), &text_options(&text), block);
            let checkpoint = planner::Checkpoint::new(&plan, &claim, &Silent);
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

/// The smallest budget a build of `input` on `host` is admitted in: the one that the
/// refusal of the budget a byte below names.
fn admitted_least(input: &BuildInput, host: impl Into<Host>) -> u64 {
    let host = host.into();
    let m = host.machine();
    let admits = |b| {
        planner::build(input, &m, &request(b, Force::default()))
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
    let below = planner::build(input, &m, &request(admitted - 1, Force::default())).unwrap();
    // The first way: the least on one thread.
    let named = &below.refusal().unwrap().ways_forward[0];
    let one = named.needs_bytes == Some(admitted);
    let alike = planner::rounded(named.needs_bytes.unwrap()) == planner::rounded(admitted);
    assert!(one || alike, "{host:?}: {named:?} of {admitted}");
    admitted
}

/// What [`from_its_least`] follows of a build.
#[derive(Clone, Copy, Default)]
struct Follow {
    /// Where, in thousandths, it builds between the budget that it completes in and the one that
    /// all its threads need; and how far above.
    between: u64,
    above: u64,
    /// Whether the identifiers may be chosen against the dictionary's hash.
    chosen: bool,
    /// Whether it builds on each side of the budgets from which the build keeps the rows that it
    /// mapped ([`keeps_rows_from`]).
    mapped: bool,
    /// Whether it asks for the least that holds what the cut counted ([`Followed::counted`]).
    counted: bool,
}

/// How a build ends from the least budget it is admitted in ([`from_its_least`]).
struct Followed {
    /// The checkpoints that refused it, each at the budget that the one before named.
    refused: Vec<At>,
    /// The budgets from which it keeps rows, and a byte less.
    keeps: Vec<u64>,
    /// The least budget that the plan of what its cut counted fits, though the build is not
    /// admitted in it.
    counted: u64,
    /// The least that it completes in, of those that it follows.
    completes: u64,
    /// How much more than all its threads need it named for them, in millionths of that need.
    beyond: u64,
}

/// Follows the build of `text` as `input` on `host` (P-14, P-22) from the least budget it is
/// admitted in, one byte below which it is refused before any work:
/// - each budget that a refusal names is larger, and the build goes on there to a later
///   checkpoint; one byte below it, the same checkpoint names it again;
/// - what is enough once the last identifiers are read, whatever the lists that are not counted
///   yet, holds what the cut counted, and the build completes in it, or in what admits it and its
///   types of node before the last where that is more;
/// - at the last, or at the first where none refuses it, it completes, with the bytes of a
///   build with no limit, and in the plan of what it counted once another call holds the rest
///   of the process's ledger ([`Rival`]); and so it does at a larger one;
/// - the plan of what its cut counted fits every budget from the one it names, and none below;
/// - it runs on the most threads that its budget holds: where they are fewer than those asked,
///   it names a budget for all of them. There it runs on them all, and below on fewer, where it
///   names one again;
/// - where the system reports no memory figure it is not refused: it takes the least that all
///   its threads need, and no more than was named for them. A budget that was named and is not
///   enough is an error; how far one is above the need is what [`Followed::beyond`] says.
fn from_its_least(
    text: &[u8],
    input: &BuildInput,
    block: usize,
    host: Host,
    follow: Follow,
) -> Result<Followed, TestCaseError> {
    use everygraph_ingest::ids::KeyKind;
    let (cores, m) = (host.cores, host.machine());
    let ran = |budget| {
        let how = How {
            budget,
            replanning: follow.chosen,
            ..How::within(host, 0)
        };
        measured(text, block, input, &how)
    };
    let completes = |budget: u64| {
        let ran = ran(Some(budget));
        match ran.built {
            Built::Done(bytes) => Ok((bytes, ran.threads)),
            other => Err(TestCaseError::fail(format!("at {budget}: {other:?}"))),
        }
    };
    let planned = |budget| planner::build(input, &m, &request(budget, Force::default())).unwrap();
    let admitted = admitted_least(input, host);
    let mut budget = admitted;
    prop_assert_eq!(ran(Some(budget - 1)).built, Built::Before);
    let (mut refused, mut all, mut named_for_all) = (Vec::new(), None, 0);
    let (mut last, mut last_set) = (None, None);
    // What the types before the last take: what is enough for the rest does not say it.
    let mut before_the_last = admitted;
    // Of a budget that nothing fits, whatever the build runs in.
    let refused_at = |read: &everygraph_ingest::build::Identifiers<'_>| {
        let refusal = planned(0).identified(read).refusal().cloned();
        refusal.unwrap().shortfall.unwrap().at_most_bytes
    };
    let (bytes, on, (keeps, counted), enough) = loop {
        let (counted, enough) = (Mutex::default(), Mutex::new(None));
        let at_cut = |cut: &everygraph_ingest::build::Cut<'_>| {
            let at = |b| planned(b).counted(cut);
            let first = at(budget)
                .refusal()
                .map_or(budget, |r| r.shortfall.as_ref().unwrap().needs_bytes);
            let span = first + (4 << 20) - budget;
            let parts = tier().pick(8, 32, 128);
            let points = (0..=parts).map(|i| budget + span * i / parts);
            let points = points.chain([first - 1, first, first + 1]);
            let fits = points.filter(|&b| b >= budget);
            let fits = fits.map(|b| (b, at(b).fits(), b >= first));
            let enough = enough.lock().unwrap().filter(|&enough| enough >= budget);
            let enough = enough.map(|enough| (enough, at(enough).fits(), true));
            let fits = fits.chain(enough).collect();
            let keeps = follow.mapped.then(|| keeps_rows_from(&at, first));
            let counts = follow.counted.then(|| least_of(0, first, |b| at(b).fits()));
            let of_plan = (keeps.unwrap_or_default(), counts.unwrap_or(first));
            *counted.lock().unwrap() = (fits, of_plan);
        };
        let at_read = |read: &everygraph_ingest::build::Identifiers<'_>| {
            *enough.lock().unwrap() = refused_at(read);
        };
        let how = How {
            at_read: &at_read,
            at_cut: &at_cut,
            replanning: follow.chosen,
            ..How::within(host, budget)
        };
        let ran_here = measured(text, block, input, &how);
        let (fits, of_plan): (Vec<_>, _) = counted.into_inner().unwrap();
        for (b, fits, expected) in fits {
            prop_assert_eq!(fits, expected, "the plan of what was counted, at {}", b);
        }
        let enough = enough.into_inner().unwrap();
        let named = match ran_here.built {
            Built::Done(bytes) => {
                all = all.or(ran_here.all_need);
                break (bytes, ran_here.threads, of_plan, enough);
            }
            Built::AtCut(named) if named.needs > budget => named,
            other => return Err(TestCaseError::fail(format!("at {budget}: {other:?}"))),
        };
        let at = Some((named.set, named.at()));
        prop_assert!(last < at, "{:?}, {:?}", refused, named);
        last = at;
        if named.needs - 1 > budget {
            let below = ran(Some(named.needs - 1)).built;
            let place = |n: &Named| (n.set, n.at());
            // Integers counted without their bitmap may name more than holds it: a byte below, the
            // build goes on past that count.
            let bitmap = named.identifiers && input.options.ids.kind != Some(KeyKind::Bytes);
            let holds = match &below {
                Built::Done(_) => bitmap,
                Built::AtCut(n) if n.needs == named.needs => place(n) == place(&named),
                Built::AtCut(n) => bitmap && place(n) > place(&named),
                _ => false,
            };
            prop_assert!(
                holds,
                "a byte below {:?}: {:.500}",
                named,
                format!("{below:?}")
            );
        }
        if named.identifiers {
            let holds = enough.is_none_or(|enough| enough >= named.needs);
            prop_assert!(
                holds && named.enough == enough,
                "{:?} of {:?}",
                named,
                enough
            );
            // Nothing is enough while a type of node is still to be read.
            let known = last_set.is_none_or(|set| set == named.set);
            prop_assert!(known, "{:?} after set {:?}", named, last_set);
            last_set = enough.map(|_| named.set);
            if enough.is_none() {
                before_the_last = named.needs;
            }
        }
        refused.push(named.at());
        budget = named.needs;
        all = named.all.filter(|_| named.exact);
        named_for_all = named.all.unwrap_or(budget).max(named_for_all);
    };
    prop_assert!(
        bytes == unlimited(text, block, input, cores),
        "the graph differs from the one built with no limit"
    );
    // What is called enough may be too little: then it is below the budget that completes. It is
    // said only by the refusal of the last type of node, to a build that the others did not refuse.
    let enough = enough.map(|enough| enough.max(before_the_last));
    let others = keeps.iter().copied().chain([budget + follow.above]);
    for other in others.chain(enough).filter(|&b| b != budget) {
        prop_assert!(completes(other)?.0 == bytes, "at {}", other);
    }
    prop_assert_eq!(all.is_some(), on < cores, "{} threads at {}", on, budget);
    let all = all.unwrap_or(budget);
    if on < cores {
        let (at_all, threads) = completes(all)?;
        prop_assert!(
            at_all == bytes && threads == cores,
            "{} threads at {}",
            threads,
            all
        );
        // At most 0.1 % below: nearer to it all the threads may run.
        let below = (all - all / 1_000).saturating_sub(budget);
        let between = budget + below * follow.between / 1_000;
        let fewer = ran(Some(between));
        prop_assert!(
            matches!(&fewer.built, Built::Done(built) if *built == bytes)
                && (on..cores).contains(&fewer.threads),
            "{} threads at {}",
            fewer.threads,
            between
        );
        let needs = fewer.all_need.expect("it runs on fewer than all");
        let (_, threads) = completes(needs)?;
        prop_assert!(
            threads == cores,
            "{} threads at {}, named at {}",
            threads,
            needs,
            between
        );
    }
    let found = ran(None);
    prop_assert!(
        found.built == Built::Done(bytes) && found.threads == cores,
        "{} threads with no memory figure, within {}: {:.500}",
        found.threads,
        found.budget,
        format!("{:?}", found.built)
    );
    prop_assert!(
        found.budget <= all.max(named_for_all),
        "{} found to be needed of {}",
        found.budget,
        all
    );
    Ok(Followed {
        refused,
        keeps,
        counted,
        completes: budget,
        beyond: all.saturating_sub(found.budget) * 1_000_000 / found.budget,
    })
}

/// The least number above `below` that `holds`, as `above` and every number above the least do.
fn least_of(mut below: u64, mut above: u64, holds: impl Fn(u64) -> bool) -> u64 {
    while above - below > 1 {
        let mid = below.midpoint(above);
        if holds(mid) {
            above = mid;
        } else {
            below = mid;
        }
    }
    above
}

/// The budgets around which the plan `at` a budget, of what a build counted at its cut, starts to
/// hold the rows its counting pass maps, in that pass and in the one that sends the items to
/// their buckets: the least that does, and a byte less, above `least` and at most 128 MiB.
fn keeps_rows_from(at: &dyn Fn(u64) -> planner::BuildPlan, least: u64) -> Vec<u64> {
    let keeps = |budget, stage| {
        let plan = at(budget);
        let mut stages = plan.stages().iter().filter(|s| s.name == stage);
        stages.any(|s| s.holders.iter().any(|h| h.name == "mapped rows"))
    };
    let mut around = Vec::new();
    for stage in ["counting", "filling"] {
        let above = least + (128 << 20);
        if !keeps(least, stage) && keeps(above, stage) {
            let from = least_of(least, above, |b| keeps(b, stage));
            around.extend([from - 1, from]);
        }
    }
    around
}

/// An input whose build a budget decides, and the checkpoints that refuse it from the least
/// budget it is admitted in ([`from_its_least`]).
struct Row {
    name: String,
    text: Box<dyn Fn() -> Vec<u8> + Send + Sync>,
    block: usize,
    options: everygraph_ingest::build::BuildOptions,
    cores: &'static [usize],
    refused: &'static [At],
    /// The rows and the blocks of a sample that read none ([`Row::guessed`]).
    guess: Option<(u64, u64)>,
    /// Whether the identifiers are chosen against the dictionary's hash.
    chosen: bool,
    /// Whether the last plan counts no byte that the build does not hold ([`Row::tight`]).
    tight: bool,
    /// Whether the cut knows how many pairs the in-adjacency has ([`Row::distinct`]).
    distinct: bool,
    /// Whether the build keeps the rows that it mapped from a budget above the least on.
    mapped: bool,
}

impl Row {
    /// The build of `text`, whose identifiers are detected, undirected, read in blocks of
    /// `block` bytes, on each number of threads of `cores`.
    fn new(
        name: impl Into<String>,
        (block, cores): (usize, &'static [usize]),
        refused: &'static [At],
        text: impl Fn() -> Vec<u8> + Send + Sync + 'static,
    ) -> Self {
        use everygraph_ingest::build::{BuildOptions, GraphOptions};
        Self {
            name: name.into(),
            text: Box::new(text),
            block,
            options: BuildOptions::new(GraphOptions::default(), threads(1)),
            cores,
            refused,
            guess: None,
            chosen: false,
            tight: false,
            distinct: false,
            mapped: false,
        }
    }

    /// The build of a [`Case`], named by it.
    fn case(case: Case, cores: &'static [usize], refused: &'static [At]) -> Self {
        let (_, input) = Case { rows: 1, ..case }.input();
        let text = move || case.input().0;
        let mut row = Self::new(format!("{case:?}"), (case.block, cores), refused, text);
        row.options = input.options;
        row
    }

    /// Its identifiers are text, whatever they look like.
    fn text_ids(mut self) -> Self {
        use everygraph_ingest::ids::KeyKind;
        self.options.ids.kind = Some(KeyKind::Bytes);
        self
    }

    /// The graph is directed, with its in-adjacency.
    fn directed(mut self, duplicates: everygraph_ingest::build::Duplicates) -> Self {
        self.options.graph.directed = true;
        self.options.graph.duplicates = duplicates;
        self
    }

    fn without_in_adjacency(mut self) -> Self {
        self.options.in_adjacency = false;
        self
    }

    /// The input is not sampled, as a compressed one: its rows and its blocks are a guess,
    /// and the read finds the real ones.
    fn guessed(mut self, rows: u64, blocks: u64) -> Self {
        self.guess = Some((rows, blocks));
        self
    }

    /// Its identifiers are chosen against the dictionary's hash.
    fn chosen(mut self) -> Self {
        self.chosen = true;
        self
    }

    /// The input is one block: the plan of its cut counts what the build reserves and no more.
    /// Without a checkpoint, on one thread, the build completes in the least budget that this
    /// plan fits, and not in a byte less.
    fn tight(mut self) -> Self {
        self.tight = true;
        self
    }

    /// Its pairs are as many as its nodes ask for at the least, in lists of one: the plan of its
    /// first cut knows what the in-adjacency holds but for the bytes of its lists.
    fn distinct(mut self) -> Self {
        self.distinct = true;
        self
    }

    /// A larger budget than the least keeps the rows that the counting pass maps, in that pass
    /// and then past the cut too: the build completes on each side of both.
    fn mapped(mut self) -> Self {
        self.mapped = true;
        self
    }

    /// The input of `text` that the planner reads.
    fn input(&self, text: &[u8]) -> BuildInput {
        use everygraph_ingest::build::Sample;
        use everygraph_ingest::hooks::open_with_chunk;
        let mut input = input_of(text, self.block, self.options);
        if let Some((rows, blocks)) = self.guess {
            let source = MemorySource::new(text);
            let reader = open_with_chunk(source, &text_options(text), self.block).unwrap();
            input.sample = Sample::new(&reader, rows, blocks);
        }
        input
    }
}

/// The build of `text` as `input` on one thread in the ledger of `budget`, with no checkpoint.
fn without_checkpoint(
    text: &[u8],
    input: &BuildInput,
    block: usize,
    host: Host,
    budget: u64,
) -> Result<(), everygraph_ingest::build::BuildError> {
    use everygraph_ingest::build::{Silent, build};
    use everygraph_ingest::hooks::open_with_chunk;
    use everygraph_ingest::ids::MemoryScratch;
    let ledger = everygraph_core::ledger_within(budget, 1, FileBytes::NONE);
    let memory = Memory::from(Arc::new(Budget::new(ledger).with_pages(host.pages())));
    let reader = open_with_chunk(MemorySource::new(text), &text_options(text), block).unwrap();
    let mut options = input.options;
    options.threads = threads(1);
    par::with_threads(threads(1), || {
        let sink = MemorySource::new(Vec::new());
        build(&reader, &options, &memory, &MemoryScratch, sink, &Silent).map(|_| ())
    })
    .unwrap()
}

/// The inputs whose builds are each decided by another part of the plan.
fn limit_cases() -> Vec<Row> {
    use At::{Counted, Identifiers, OutAdjacency, Replanned, Transposed};
    use everygraph_ingest::build::Duplicates::{Collapse, Events, Sum};
    use everygraph_ingest::hooks::key_hash;
    const MIB: usize = 1 << 20;
    let rows = |rows: &mut dyn Iterator<Item = (u64, u64)>, name: &str| {
        rows.flat_map(|(s, t)| format!("{name}{s} {name}{t}\n").into_bytes())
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
    let hi = |key: &[u8], seed| key_hash(key, seed).0;
    let mut all = Vec::new();

    // The dictionary's passes bind once the identifiers are read: their first block names 2
    // of 100,000, or fewer than it seems (its first rows name long ones), or none of the
    // long ones is kept by its sketch, which holds 6 of 429 long ones among 300,000 on
    // average, and none with these prefixes (about one input in 350).
    all.push(
        Row::new(
            "100,000 after a sparse block",
            (64 << 10, &[2]),
            &[Identifiers],
            || {
                let mut text = sparse_block('a', 'b', 64 << 10);
                for i in (0..100_000).step_by(2) {
                    text.extend_from_slice(format!("n{i} n{}\n", i + 1).as_bytes());
                }
                text
            },
        )
        .text_ids(),
    );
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
            duplicates: Sum,
            hubs: Some(Hubs::Out),
            ..InputShape::PLAIN
        },
        cores: 2,
    };
    all.push(Row::case(long_first, &[2], &[Identifiers]));
    let plain = Case {
        rows: 15_151,
        nodes: 36_267,
        block: 22_562,
        directed: false,
        in_adjacency: true,
        names: Names::TEXT,
        shape: InputShape {
            duplicates: Collapse,
            ..InputShape::PLAIN
        },
        cores: 3,
    };
    all.push(Row::case(plain, &[3], &[Identifiers]));
    for prefix in ["n24_", "n468_"] {
        let text = move || rare_long(prefix);
        all.push(
            Row::new(
                format!("rare long {prefix}"),
                (MIB, &[2]),
                &[Identifiers],
                text,
            )
            .text_ids(),
        );
    }

    // Identifiers chosen against the dictionary's hash with seed 0, after a first block that
    // names 2. A sketch that disagrees with its sample is read again with the next seed, and
    // the build is decided once its identifiers are read: 150,000 whose hash has its top bit
    // set, which the sketch counts as 8,478; 300,000, one in six of 1,000 bytes and none of
    // those with a hash in the lowest 1/32, so that no long one is in the sketch. 400,000
    // whose hash has its top bit set with seeds 0 to 2: every seed disagrees, and the build is
    // planned from the identifiers read, wherever they fall, and built with seed 3. 230,000
    // against both halves of the hash: of those below 2^61 the first 6,000, of the others
    // those the sample leaves out. The sketch counts a quarter of them and agrees with its
    // sample; the dictionary then fails on its budget, and the build is planned again.
    let chosen = |name: &str, refused, text: Box<dyn Fn() -> Vec<u8> + Send + Sync>| {
        Row::new(name, (64 << 10, &[2]), refused, text)
            .text_ids()
            .chosen()
    };
    all.push(chosen(
        "chosen: top bit",
        &[Identifiers],
        Box::new(move || after_two(150_000, |_| 0, |k| hi(k, 0) >> 63 == 1)),
    ));
    all.push(chosen(
        "chosen: no long one",
        &[Identifiers],
        Box::new(move || {
            let len = |i: u64| if i.is_multiple_of(6) { 1_000 } else { 0 };
            after_two(300_000, len, |k| k.len() < 1_000 || hi(k, 0) >> 59 != 0)
        }),
    ));
    all.push(chosen(
        "chosen: every seed",
        &[Identifiers],
        Box::new(move || {
            let top = |k: &[u8]| (0..3).all(|seed| hi(k, seed) >> 63 == 1);
            after_two(400_000, |_| 0, top)
        }),
    ));
    all.push(chosen(
        "chosen: both halves",
        &[Identifiers, Replanned],
        Box::new(|| {
            let mut low = 0;
            let keep = |k: &[u8]| {
                let (hi, lo) = key_hash(k, 0);
                if hi >> 61 != 0 {
                    return lo.trailing_zeros() < 10;
                }
                low += 1;
                low <= 6_000
            };
            after_two(230_000, |_| 0, keep)
        }),
    ));

    // The bitmap of integer identifiers takes what they give wherever they fall, 260 bytes
    // for a range of 65,536 that has at most 96 of them. Identifiers 65,536 apart after a
    // dense first block; 2,000,000 after a first block that names 2, 48 apart (the dense rule
    // keeps their bitmap, of 12 MB), and half as many 1,000 apart (hashed, from a set of 5 MB);
    // and 6,000 that are 65,536 apart, in rows of 2 KB: the budget named holds a block, their
    // bitmap and one worker, with nothing to spare.
    all.push(Row::new(
        "sparse after a dense block",
        (MIB, &[1, 4]),
        &[Counted],
        sparse_after_a_dense_block,
    ));
    for (n, step) in [(2_000_000, 48), (1_000_000, 1_000)] {
        let text = move || integers_after_two(n, step);
        all.push(Row::new(
            format!("{n}, {step} apart"),
            (64 << 10, &[2]),
            &[Identifiers],
            text,
        ));
    }
    all.push(Row::new(
        "one worker beside a block",
        (4 * MIB, &[1]),
        &[Identifiers],
        || {
            let mut text = sparse_block('5', '7', 4 << 20);
            for k in 1..=6_000_u64 {
                text.extend_from_slice(format!("0{:>2000}\n", k * 65_536).as_bytes());
            }
            text
        },
    ));

    // Each holder of the dictionary binds at the least admitted: its passes, the bitmap's
    // table, the hash function's parts beside the item counts; the blocks read at once
    // (20 MiB or more) beside one worker; the bitmap tried, then given up at an identifier
    // of 5,000,000,000. And inputs that failed once.
    let case = |rows, nodes, block, (directed, in_adjacency), names| Case {
        rows,
        nodes,
        block,
        directed,
        in_adjacency,
        names,
        shape: InputShape::PLAIN,
        cores: 1,
    };
    let (integers, text) = (Names::INTEGERS, Names::TEXT);
    for (case, cores) in [
        (
            case(687, 218_545, 8_931, (false, false), integers),
            &[1][..],
        ),
        (case(19_575, 280_269, 35_956, (false, false), text), &[4]),
        (case(9_947, 91_532, 5_155, (true, false), text), &[3]),
        (case(2_832, 97_598, 42_835, (true, true), text), &[2]),
        (case(897, 146_775, 39_619, (true, false), integers), &[4]),
        (case(301, 201_986, 4_288, (true, false), integers), &[5]),
        (case(199_946, 295_661, 3_855_049, (true, true), text), &[1]),
        (
            case(2_000_000, 1_000, 4 * MIB, (false, false), integers),
            &[4, 8],
        ),
        (
            case(2_000_000, 1_000, 24 * MIB, (false, false), integers),
            &[1],
        ),
        (
            case(5_000, 50_000, MIB, (false, false), Names::Tail),
            &[1, 3],
        ),
        (case(3_000, 50_000, MIB, (false, false), Names::Tail), &[1]),
        (case(3_000, 50_000, MIB, (true, true), Names::Types), &[1]),
        (
            case(3_000, 50_000, MIB, (true, true), Names::TypesOfRows(5)),
            &[1, 3],
        ),
        (case(6_776, 93_819, 4_096, (false, false), text), &[5]),
        (case(7_125, 8_099, 4_096, (false, false), text), &[1]),
        (case(150_708, 293_102, 323_569, (true, false), text), &[6]),
        (case(1, 2, 4_096, (false, false), integers), &[2]),
    ] {
        all.push(Row::case(case, cores, &[]));
    }
    // The last identifier ends the bitmap, whose room is given back before the dictionary's
    // passes: its cut names for all the threads what they need, not the bitmap beside the passes.
    let mut ended = case(261_296, 81_046, 19_874, (true, true), Names::Tail);
    ended.shape.hubs = Some(Hubs::In);
    all.push(Row::case(ended, &[4], &[]));
    // Each of the sets of 64 types is made beside those before it; and 9 types of which the sample
    // has two, for the rows are sorted by them, each with one number at both ends, which is no loop.
    let of_types = case(
        40_000,
        2_000,
        1 << 18,
        (false, false),
        Names::TypesOfRows(64),
    );
    all.push(Row::case(of_types, &[1], &[Counted]));
    // Each of 8 types is refused for what its read found, and the last budget named holds them all:
    // their bitmaps end in the middle of a container, which is reserved whole.
    let in_the_middle = case(400_000, 100_000, MIB, (true, true), Names::TypesOfRows(8));
    all.push(Row::case(in_the_middle, &[1], &[Identifiers; 8]));
    // The first of 14 types is refused for more than what is enough from the last on, which refuses
    // nothing: no refusal says that figure, and it is no promise.
    let mut first_takes_most = Case {
        cores: 5,
        ..case(
            75_594,
            241_512,
            52_166,
            (true, true),
            Names::TypesOfRows(14),
        )
    };
    (first_takes_most.shape.weight, first_takes_most.shape.time) = (true, true);
    all.push(Row::case(first_takes_most, &[5], &[Identifiers]));
    let sorted = || {
        let mut text = String::from("source_type source target_type target\n");
        for row in 0..80_000 {
            let of_type = row / 10_000;
            text += &format!("type{of_type} {row} type9 {row}\n");
        }
        text.into_bytes()
    };
    all.push(Row::new("sorted by type", (1 << 18, &[4]), &[], sorted));
    // The sizes of the in-lists, which a directed graph without its in-adjacency counts once its
    // lists are written, take the most: two nodes for each row, in the sets of 12 types.
    let counted_last = || {
        let mut text = String::from("source_type source target_type target\n");
        for row in 0..360_000 {
            let of_type = row / 30_000;
            text += &format!("type{of_type} {row} type{of_type} {}\n", row + 500_000);
        }
        text.into_bytes()
    };
    let row = Row::new(
        "in-lists counted last",
        (10_000, &[1]),
        &[Counted],
        counted_last,
    );
    all.push(row.directed(Sum).without_in_adjacency());

    // Inputs whose lists take the memory apart in every way: a path, whose rounds are many
    // and whose buckets are full; rows sorted by their source; text identifiers; a hub at the
    // end, which only the cut knows. Sampled, and not.
    let path = move || rows(&mut (0..300_000).map(|i| (i, i + 1)), "");
    let sorted = move || {
        let mut sorted = random(400_000, 50_000);
        sorted.sort_unstable();
        rows(&mut sorted.into_iter(), "")
    };
    let named = move || rows(&mut random(150_000, 80_000).into_iter(), "node-");
    let hub = move || {
        let hub = (0..400_000).map(|i| (1_000 + i % 20_000, 7));
        rows(&mut random(120_000, 50_000).into_iter().chain(hub), "")
    };
    let on = (MIB, &[1, 16][..]);
    all.push(Row::new("path", on, &[], path));
    all.push(Row::new("path, directed", on, &[], path).directed(Events));
    all.push(Row::new("sorted rows", on, &[], sorted));
    all.push(Row::new("text", on, &[], named));
    for (duplicates, refused) in [(Events, &[Counted][..]), (Collapse, &[]), (Sum, &[])] {
        let name = format!("hub, {duplicates:?}");
        all.push(Row::new(name, on, refused, hub).directed(duplicates));
    }
    for (cores, rows, blocks) in [(&[1][..], 1_000, 1), (&[16], 5_000_000, 64)] {
        let on = (MIB, cores);
        let path = Row::new("path, guessed", on, &[Identifiers, Counted], path);
        all.push(path.guessed(rows, blocks));
        all.push(Row::new("text, guessed", on, &[Counted], named).guessed(rows, blocks));
        let hub = Row::new("hub, guessed", on, &[Counted], hub).directed(Events);
        all.push(hub.guessed(rows, blocks));
    }

    // Pairs collapsed or summed whose longest list decides at the first cut: refused there at
    // most, for the in-adjacency has short lists.
    const IN_LISTS: &[At] = &[Identifiers, OutAdjacency, Transposed];
    let one_row = || b"1 2\n".to_vec();
    let repeated = || b"1 2\n".repeat(400_000);
    let one_source = move || rows(&mut (1..400_000).map(|i| (0, i)), "");
    let one_target = move || rows(&mut (1..400_000).map(|i| (i, 0)), "");
    for duplicates in [Collapse, Sum] {
        let on = (MIB, &[1, 4, 16][..]);
        let of = |mut row: Row| {
            row.name += &format!(", {duplicates:?}");
            row.directed(duplicates)
        };
        all.push(of(Row::new("one row", on, &[], one_row)));
        all.push(of(Row::new(
            "one row, repeated",
            on,
            &[OutAdjacency],
            repeated,
        )));
        all.push(of(Row::new(
            "one source",
            (MIB, &[4]),
            &[OutAdjacency],
            one_source,
        )));
    }

    // The in-list of one node is as long as the rows can make it: what is enough, named before that
    // list is counted, holds it.
    let one_target = Row::new("one target", (4_096, &[1]), IN_LISTS, one_target);
    all.push(one_target.directed(Collapse).guessed(1_000, 1));

    // Pairs collapsed that all are distinct, on many nodes and in small blocks: the in-adjacency
    // decides, for it holds the index of the out-adjacency beside its own.
    let apart = move || rows(&mut (0..1_200_000).map(|i| (i, i + 2_000_000)), "");
    let apart = Row::new("apart", (4_096, &[1]), IN_LISTS, apart).directed(Collapse);
    // About the blocks that it has: they are so small that their tallies count.
    all.push(apart.guessed(1_000, 4_400).distinct());

    // Long lists at the end of the input. One hub binds on any number of threads; eight take
    // more on eight threads, which hash a list each, than on one, where the dictionary's
    // working set can bind instead.
    const LISTS: &[At] = &[Identifiers, Counted];
    for (nodes, pad, (hubs, rows), (block, cores), directed, refused) in [
        (2_000, None, (1, 600_000), (MIB, &[4]), false, LISTS),
        (40_000, None, (1, 400_000), (4_096, &[8]), false, &[Counted]),
        (
            280_000,
            Some(0),
            (1, 400_000),
            (4_096, &[8]),
            false,
            &[Counted],
        ),
        (
            280_000,
            Some(60),
            (8, 1_000_000),
            (4_096, &[8]),
            false,
            &[Identifiers],
        ),
        (
            280_000,
            Some(30),
            (8, 750_000),
            (4_096, &[8]),
            false,
            &[Identifiers],
        ),
        (
            2_000,
            None,
            (1, 400_000),
            (4_096, &[8]),
            true,
            &[OutAdjacency, Transposed],
        ),
    ] {
        let first = Case {
            names: pad.map_or(integers, |pad| Names::Text { long: 140_000, pad }),
            shape: InputShape {
                duplicates: if directed { Collapse } else { Events },
                ..InputShape::PLAIN
            },
            ..case(140_000, nodes, block, (directed, directed), integers)
        };
        let mut row = Row::case(first, cores, refused);
        row.name = format!("{hubs} hubs of {rows} rows after {first:?}");
        row.text = Box::new(move || with_late_hubs(first.input().0, hubs, rows, pad.is_some()));
        all.push(row);
    }
    // In-lists far longer than the out-lists, known once the out-adjacency is written, for its
    // pairs are collapsed. And out-lists far longer than the in-lists.
    let in_hub = || {
        let random = build_keys(300_000, 1_000, MIB, true, false).0;
        with_late_hubs(random, 1, 1_000_000, false)
    };
    all.push(Row::new("in-hub", (MIB, &[1, 4]), IN_LISTS, in_hub).directed(Collapse));
    let out_hubs = move || rows(&mut (0..1_600_000).map(|i| (i % 8, 8 + i / 8)), "");
    all.push(Row::new("out-hubs", (MIB, &[8]), &[Counted], out_hubs).directed(Events));

    // One block, whose sample is the whole input. 500,000 identifiers of degree 1.
    let wide = move || rows(&mut (0..250_000).map(|i| (i, i + 1_000_000)), "");
    all.push(Row::new("wide, one block", (4 * MIB, &[1, 8]), &[], wide).tight());
    let few = || build_keys(20_000, 5_000, 4 * MIB, true, false).0;
    let few = Row::new("random, one block", (4 * MIB, &[1, 8]), &[], few);
    all.push(few.directed(Events).without_in_adjacency().tight());
    let wide_hub = move || with_late_hubs(wide(), 1, 1_000_000, false);
    all.push(Row::new(
        "wide, a late hub",
        (MIB, &[3]),
        &[Counted],
        wide_hub,
    ));

    // The rows that the counting pass maps are kept from a budget above the least on.
    let mapped = |rows, nodes, block, text| move || build_keys(rows, nodes, block, false, text).0;
    let row = mapped(165_279, 263_232, 2_860_849, true);
    let row = Row::new("mapped, text", (2_860_849, &[1, 4]), &[], row).text_ids();
    all.push(row.directed(Events).without_in_adjacency().mapped());
    let row = mapped(270_000, 540_000, MIB, false);
    all.push(Row::new("mapped, integers", (MIB, &[1, 8]), &[], row).mapped());
    let row = mapped(12_538, 23_449, 4_096, true);
    all.push(Row::new("mapped, small blocks", (4_096, &[1]), &[], row).text_ids());
    let row = mapped(200_000, 50_000, MIB, false);
    all.push(Row::new("mapped, random", (MIB, &[1]), &[], row));
    all
}

/// The budgets that a build's refusals name complete, on each input that another part of the
/// plan decides ([`limit_cases`]), with [`from_its_least`]: refused at the checkpoints
/// that each says, and at no other. Each number of threads runs with and without pages, in
/// turn at tier `pr`.
#[test]
fn the_budgets_a_build_names_complete_where_each_part_of_it_decides() {
    let rows = limit_cases();
    let next = AtomicUsize::new(0);
    let check = |row: &Row, turn: usize| {
        let text = (row.text)();
        let input = row.input(&text);
        for (k, &cores) in row.cores.iter().enumerate() {
            for host in Host::in_turn(cores, turn + k) {
                let what = format!("{}, {host:?}", row.name);
                let follow = Follow {
                    between: 500,
                    above: 150_000,
                    chosen: row.chosen,
                    mapped: row.mapped && cores == 1,
                    counted: row.tight || row.distinct,
                };
                let followed = from_its_least(&text, &input, row.block, host, follow);
                let followed = followed.unwrap_or_else(|e| panic!("{what}: {e}"));
                assert_eq!(followed.refused, row.refused, "{what}");
                // The search at a checkpoint ends within a part in 1,024 of the least.
                let beyond = followed.beyond;
                assert!(beyond < 1_000, "{what}: {beyond} millionths too many");
                if follow.mapped {
                    // Of the counting pass, and of the one after the cut.
                    assert_eq!(followed.keeps.len(), 4, "{what}");
                }
                if row.distinct {
                    let ledger = |b| everygraph_core::ledger_within(b, 1, FileBytes::NONE);
                    let [least, needs] = [followed.counted, followed.completes].map(ledger);
                    let near = needs - needs / 20..needs;
                    assert!(near.contains(&least), "{what}: {least} counted of {needs}");
                }
                if row.tight {
                    let alone =
                        |budget| without_checkpoint(&text, &input, row.block, host, budget).is_ok();
                    let least = followed.counted;
                    assert!(alone(least) && !alone(least - 1), "{what}: {least}");
                }
            }
        }
    };
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                loop {
                    let turn = next.fetch_add(1, Ordering::Relaxed);
                    let Some(row) = rows.get(turn) else { break };
                    check(row, turn);
                }
            });
        }
    });
}

/// [`from_its_least`] on random inputs ([`inputs`]), in four runs at once: a case
/// builds its graph about ten times, and a case of a million rows takes seconds for each.
/// The first run alone replays the cases that failed once; each saves the one that fails, made
/// smaller in at most 8 tries, for each is a whole case. How far the budgets named for all the
/// threads are above the need is printed, and is no error: what a build has not counted yet is as
/// much as it can be. That they are near it is for the inputs of the test above.
#[test]
fn a_build_is_decided_at_its_cut_with_the_exact_smallest_budget() {
    use everygraph_oracle::strategies::{config, config_without_replay};
    use proptest::test_runner::{Config, TestRunner};

    const AT_ONCE: u32 = 4;
    let cases = tier().pick(8_u32, 24, 240).div_ceil(AT_ONCE);
    let budgets = (0_u64..1_000, 0_u64..(4 << 20));
    let beyond = AtomicU64::new(0);
    std::thread::scope(|scope| {
        let runs: Vec<_> = (0..AT_ONCE)
            .map(|run| {
                let config = Config {
                    source_file: Some(file!()),
                    max_shrink_iters: 8,
                    ..if run == 0 {
                        config(cases)
                    } else {
                        config_without_replay(cases)
                    }
                };
                let (budgets, beyond) = (budgets.clone(), &beyond);
                scope.spawn(move || {
                    let mut runner = TestRunner::new(config);
                    let run = runner.run(
                        &(inputs(), any::<bool>(), budgets),
                        |(case, paged, budgets)| {
                            let (text, input) = case.input();
                            let host = Host {
                                cores: case.cores,
                                paged,
                            };
                            let (between, above) = budgets;
                            let follow = Follow {
                                between,
                                above,
                                ..Follow::default()
                            };
                            let followed = from_its_least(&text, &input, case.block, host, follow)?;
                            beyond.fetch_max(followed.beyond, Ordering::Relaxed);
                            Ok(())
                        },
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
    let beyond = beyond.into_inner();
    eprintln!("all the threads need at most {beyond} millionths less than was named for them");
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
/// 1 MiB) and whose later blocks name 3,000 more, 65,536 apart (`0 k*65536` among 4 MiB
/// of `5 7`), all below the bitmap's limit.
fn sparse_after_a_dense_block() -> Vec<u8> {
    let mut text = Vec::new();
    for i in 0..87_000_u64 {
        text.extend_from_slice(format!("{} {}\n", 2 * i, 2 * i + 1).as_bytes());
    }
    let filler = (4_usize << 20) / 4 / 3_000;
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
    let refused = planner::build(&input, &m, &request(2 << 30, Force::default())).unwrap_err();
    assert_eq!(refused.error, "UsageError");
    check_schema("error:1", &json(&refused.to_json()));
    assert!(planner::build(&input, &m, &request(1 << 30, Force::default())).is_ok());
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
    let plan = planner::build(&input, &m, &request(3 * least, Force::default())).unwrap();
    let (admitted, budget) = plan.admit(&root).unwrap();
    assert_eq!(root.used(), 3 * least);
    // Another build: what is left is less than its budget.
    let (second, small) = plan.admit(&root).unwrap();
    assert!(second.budget() < plan.budget() && second.fits());
    assert_eq!(root.used(), 3 * least + second.budget() - PROCESS_RESERVE);
    drop(small);
    // A ledger that another call leaves half of the least beyond the process's part:
    // refused before any work.
    let tight = planner::process_ledger(2 * least, Pages::HEAP).unwrap();
    let left = (least - PROCESS_RESERVE) / 2;
    let busy = Budget::within(&tight, 1 << 30, 2 * least - PROCESS_RESERVE - left).unwrap();
    let within = planner::build(&input, &m, &request(2 * least, Force::default())).unwrap();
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
        let checkpoint = planner::Checkpoint::new(&admitted, &budget, &Silent);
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

/// The last stage of a transposition holds the pass of the graph's identity over the
/// out-adjacency written, as the format counts it, on all the threads of the build: a stage that
/// is not the largest, so that no budget depends on it. A hub that every pair ends at, its pairs
/// collapsed, on 1 thread and on 4.
#[test]
fn the_plan_of_a_transposition_holds_the_pass_of_the_identity() {
    use everygraph_ingest::build::{BuildOptions, Duplicates, GraphOptions, Silent, build};
    use everygraph_ingest::hooks::open_with_chunk;
    use everygraph_ingest::ids::MemoryScratch;
    let block = 1 << 16;
    let (random, _) = build_keys(30_000, 1_000, block, true, false);
    let text = with_late_hubs(random, 1, 100_000, false);
    let graph = GraphOptions {
        directed: true,
        duplicates: Duplicates::Collapse,
        ..GraphOptions::default()
    };
    let input = input_of(&text, block, BuildOptions::new(graph, threads(1)));
    for (cores, paged) in [(1, false), (4, true)] {
        let host = Host { cores, paged };
        let plan = planner::build(&input, &host.machine(), &request(1 << 30, Force::default()));
        let root = planner::process_ledger(1 << 30, host.pages()).unwrap();
        let (plan, claim) = plan.unwrap().admit(&root).unwrap();
        let memory = Memory::from(Arc::clone(&claim));
        let checkpoint = planner::Checkpoint::new(&plan, &claim, &Silent);
        let reader = open_with_chunk(MemorySource::new(&text[..]), &text_options(&text), block);
        let sink = MemorySource::new(Vec::new());
        let options = plan.options();
        let reader = reader.unwrap();
        let built = build(&reader, options, &memory, &MemoryScratch, sink, &checkpoint);
        let (sink, _) = built.unwrap().commit(Provenance::default()).unwrap();
        let file = Container::open(sink).unwrap();
        let section = |name| file.section(name).unwrap().as_slice().unwrap().to_vec();
        let out = AdjacencyIndex::parse(&section("adjacency.out.index")).unwrap();
        let mut longest: Vec<u64> = out.degrees(0..out.nodes()).map(u64::from).collect();
        longest.sort_unstable_by(|a, b| b.cmp(a));
        longest.truncate(cores);
        let (nodes, entries) = (u64::from(out.nodes()), out.entries());
        let rounding = host.pages().rounding();
        let pass = identity::pass_bytes(nodes, entries, out.data_bytes(), None, &longest, rounding);
        let transposed = checkpoint.transposed().expect("the transposition's cut");
        assert_eq!(transposed.threads().get(), cores);
        let sealing = transposed.stages().iter().find(|s| s.name == "sealing");
        let of_pass = |h: &&planner::PlanHolder| h.name == "graph identity";
        let held = sealing.unwrap().holders.iter().filter(of_pass);
        let held: u64 = held.map(|h| h.least).sum();
        assert!(
            held >= pass && pass > 0,
            "{host:?}: {held} held for a pass of {pass}"
        );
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
    use everygraph_ingest::build::{BuildError, Regime, Silent, build};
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
        // The build within `budget` with its `k`-th reservation refused: whether it spilled,
        // or its error; the budget its checkpoint named, when that refused the
        // build; and whether the build asked for a `k`-th reservation. The build wrote
        // the graph of a build with no limit, or no graph, and the ledger is back at
        // its start.
        let attempt = |budget: u64, k: u64| {
            let what = format!("case {case}, {budget} bytes, reservation {k}");
            let root = planner::process_ledger(budget, Pages::HEAP).unwrap();
            let baseline = root.used();
            let plan = planner::build(&input, &m, &request(budget, Force::default())).unwrap();
            let (plan, claim) = plan.admit(&root).unwrap();
            let failing = Failing::new(Arc::clone(&claim), k);
            let memory = failing.memory();
            let reader = open_with_chunk(MemorySource::new(&text[..]), &text_options(&text), block);
            let checkpoint = planner::Checkpoint::new(&plan, &claim, &Silent);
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
                .map(|(_, report)| report.regime)
            })
            .unwrap();
            // A dictionary that failed on its budget is planned again, and refused there.
            let named = checkpoint
                .refusal()
                .map(|r| r.shortfall.as_ref().unwrap().needs_bytes);
            drop((memory, claim));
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
        let regime = loop {
            match attempt(budget, u64::MAX) {
                (Ok(regime), ..) => break regime,
                (Err(e), Some(named), _) if named > budget && checkpoints < 3 => {
                    assert!(spill, "case {case} at {budget}: {e:?}");
                    budget = named;
                    checkpoints += 1;
                }
                (Err(e), named, _) => panic!("case {case} at {budget}: {e:?}, named {named:?}"),
            }
        };
        let on_disk = regime == Regime::OnDisk;
        assert_eq!(on_disk, spill, "case {case} at {budget}");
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
            let ran = measured(&text, 1 << 16, &input, &How::within(cores, budget));
            assert!(matches!(ran.built, Built::Done(_)), "{what} at {budget}");
            (ran.peak, ran.estimate)
        };
        let (small, large) = (1 << 30, 1 << 34);
        let (peak, estimate) = at(small);
        assert!(peak <= estimate, "{what}: {peak} above {estimate}");
        assert_eq!(at(large), (peak, estimate), "{what}");
        let ledger = everygraph_core::ledger_within(small, cores, FileBytes::NONE);
        assert!(estimate < ledger, "{what}: {estimate} of {ledger}");
    }
}

/// The peak that the plan of a read says is what its sample shows, and not its budget: the same at
/// 1 GiB and at 16 times that, with the budget as its high end. The source of truth is the run: of
/// integers and of text, on one thread and on eight, it holds at most a quarter more, and no less
/// than a third, where the input was sampled, whole or in part, and where it was only guessed at
/// and has the four rows for each identifier that the guess gives it; and so it does where the
/// rows are too many to be kept, and the lists hold the most while they are finished. Where the
/// items do not fit, they take what the budget leaves: the plan says the budget, and that it is
/// that. It fails when the plan says its budget, each holder at its least, the identifiers in one
/// worker's table, no dictionary where the sample held more than the least of one, or lists that
/// are finished without the items they are made of; or when it guesses at fewer identifiers.
#[test]
fn the_peak_that_a_plan_says_is_what_its_sample_shows() {
    use everygraph_ingest::build::Sample;
    use everygraph_ingest::hooks::open_with_chunk;
    let peak = |input: &BuildInput, cores: usize, budget| {
        let m = Host::from(cores).machine();
        let plan = planner::build(input, &m, &request(budget, Force::default())).unwrap();
        assert!(plan.fits(), "{budget}");
        let [peak, ..] = plan.estimates();
        assert_eq!(peak.high, budget);
        peak
    };
    let (small, large) = (1 << 30, 1 << 34);
    let case = |(rows, nodes), names, block, cores| Case {
        rows,
        nodes,
        block,
        directed: true,
        in_adjacency: true,
        names,
        shape: InputShape::PLAIN,
        cores,
    };
    let holds = |(text, input): (&[u8], &BuildInput), block, cores, budget| {
        let shown = peak(input, cores, budget);
        assert_ne!(shown.basis, "budget");
        let ran = measured(text, block, input, &How::within(cores, budget));
        assert!(matches!(ran.built, Built::Done(_)));
        let said = everygraph_core::ledger_within(shown.value, cores, FileBytes::NONE);
        assert!(
            ran.peak <= said * 5 / 4 && said <= 3 * ran.peak,
            "{}: {said} for {}, blocks of {block}, {cores} threads",
            shown.basis,
            ran.peak
        );
    };
    let (few, many) = ((300_000, 200_000), (2_000_000, 100_000));
    let (whole, part) = (8 << 20, 1 << 18);
    let long = |pad| Names::Text {
        long: u64::MAX,
        pad,
    };
    let sampled = [
        (Names::INTEGERS, whole),
        (Names::INTEGERS, part),
        (Names::TEXT, whole),
        (Names::TEXT, part),
        (long(30), whole),
    ];
    let sampled = sampled.map(|(names, block)| (few, names, block, false));
    // As the guess has it: four rows for each identifier, and text of 16 bytes.
    let guessed = [
        (Names::INTEGERS, whole),
        (Names::INTEGERS, part),
        (long(9), whole),
        (long(9), part),
    ];
    let guessed = guessed.map(|(names, block)| ((400_000, 100_000), names, block, true));
    for (of, names, block, guess) in sampled.into_iter().chain(guessed) {
        for cores in [1, 8] {
            let (text, mut input) = case(of, names, block, cores).input();
            if guess {
                let text = MemorySource::new(&text[..]);
                let reader = open_with_chunk(text, &Default::default(), block).unwrap();
                let (rows, blocks) = (input.sample.rows, input.sample.blocks);
                input.sample = Sample::new(&reader, rows, blocks);
            }
            let values = [small, large].map(|budget| peak(&input, cores, budget).value);
            assert_eq!(values[0], values[1], "{names:?}");
            holds((&text, &input), block, cores, small);
        }
    }
    for cores in [1, 8] {
        let (text, input) = case(many, Names::INTEGERS, part, cores).input();
        holds((&text, &input), part, cores, small / 4);
    }
    let (_, input) = case(few, Names::INTEGERS, whole, 1).input();
    let least = admitted_least(&input, 1);
    let taken = peak(&input, 1, least);
    assert_eq!((taken.value, taken.basis), (least, "budget"));
}

/// A build refused before any work (P-13, P-14): no thread fits. It names the largest
/// holders of the largest stage of the build on the threads asked, and what they need; its
/// ways are the least on one thread and the least on all, one way where the two round
/// alike, or a machine. From the least on one thread the build takes the most threads that
/// fit, and says what all need where they are fewer.
#[test]
fn a_build_refused_before_any_work_names_one_thread_and_all() {
    use planner::Breakdown;

    let plan = |input: &BuildInput, cores: usize, budget: u64, total: Option<u64>| {
        let m = Machine {
            cores: threads(cores),
            memory: total.map(|t| SystemMemory::new(t, t, None, None)),
            ..machine()
        };
        planner::build(input, &m, &request(budget, Force::default())).unwrap()
    };
    let refused = |input: &BuildInput, cores, budget, total| {
        let plan = plan(input, cores, budget, total);
        plan.refusal().expect("a plan that does not fit").clone()
    };
    let budgets = |r: &Refusal| -> Vec<u64> {
        r.ways_forward
            .iter()
            .map(|w| w.needs_bytes.unwrap())
            .collect()
    };

    // An input whose least on one thread and on four round apart.
    let (_, input) = build_input(30_000, 2_000, 1 << 16, false);
    let [least, all] = budgets(&refused(&input, 4, 1, None))[..] else {
        panic!("one way");
    };
    assert!(planner::rounded(least) < planner::rounded(all));
    for (given, total, ways) in [
        (1, None, vec![least, all]),
        (least - 1, None, vec![least, all]),
        (1, Some(all), vec![least, all]),
        (1, Some(all - 1), vec![least]),
        (1, Some(least), vec![least]),
        (1, Some(least - 1), vec![least]),
    ] {
        let r = refused(&input, 4, given, total);
        assert_eq!(budgets(&r), ways, "{given} of {total:?}");
        let s = r.shortfall.as_ref().unwrap();
        assert_eq!((s.needs_bytes, s.threads, s.budget_bytes), (all, 4, given));
        assert_eq!(s.smallest_budget_bytes, None, "a build has no bound");
        assert_eq!(s.beyond_machine, total == Some(least - 1), "{total:?}");
        assert_eq!(r.machine_memory_bytes, total);
        assert_eq!(r.when, planner::RefusedAt::Before);
    }
    assert_eq!(budgets(&refused(&input, 1, least - 1, None)), [least]);
    let mut on = 1;
    for given in [least, least.midpoint(all), all - 1] {
        let fits = plan(&input, 4, given, None);
        let t = fits.threads().get();
        assert!(fits.fits() && (on..4).contains(&t), "{given}: {t}");
        assert_eq!(
            (fits.threads_asked().get(), fits.all_need()),
            (4, Some(all))
        );
        on = t;
    }
    assert_eq!(plan(&input, 4, all, None).threads().get(), 4);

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
    // round to one budget, the one way.
    let mut large = input.clone();
    large.sample.rows *= 40_000;
    large.sample.blocks *= 40_000;
    large.sample.sets[0].nodes *= 40_000;
    assert_eq!(budgets(&refused(&large, 2, 1, None)).len(), 1);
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
    use everygraph_ingest::build::{BuildPhase, DirectedFrom, ITEMS, Sample, resident_bytes};
    use everygraph_ingest::hooks::open_with_chunk;

    let (text, input) = build_input(200_000, 150_000, 1 << 16, true);
    let reader =
        open_with_chunk(MemorySource::new(&text[..]), &text_options(&text), 1 << 16).unwrap();
    let site = |kept: &'static [BuildPhase]| planner::BuildSite {
        python: "eg.read(\"e.txt\")",
        command: "everygraph ingest e.txt",
        input: std::path::Path::new("e.txt"),
        input_bytes: text.len() as u64,
        parquet_files: None,
        nodes: None,
        layout: reader.layout(),
        kept,
        directed_from: DirectedFrom::Caller,
        scratch: std::path::Path::new("."),
        scratch_from: Origin::Default,
        scratch_storage: None,
        output: None,
        output_storage: None,
        one_disk: false,
    };
    let m = Machine {
        cores: threads(2),
        ..machine()
    };
    let planned = |input: &BuildInput, budget: u64| {
        planner::build(input, &m, &request(budget, Force::default())).unwrap()
    };
    let document = |plan: &planner::BuildPlan, kept| json(&plan.to_json(&site(kept)));
    let figure = |value: f64, low: f64, high: f64, basis: &str| serde_json::json!({"value": value, "low": low, "high": high, "basis": basis});
    let no_bound = u64::MAX as f64;

    // How the rows and the identifiers are known: the text has more of these than two for each of
    // so few rows. A text that is its header has none, and no bytes of any.
    let empty = input_of(b"source target\n", 1 << 16, input.options);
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
            figure(250.0, 0.0, no_bound, "model"),
            "model",
        ),
        (
            1000,
            100,
            1,
            figure(1000.0, 1000.0, 1000.0, "exact"),
            figure(2000.0, 100.0, 2000.0, "sampled"),
            "sampled",
        ),
        (
            1000,
            100,
            3,
            figure(1000.0, 700.0, 1300.0, "sampled"),
            figure(2000.0, 100.0, 2000.0, "sampled"),
            "sampled",
        ),
    ] {
        let mut sampled = if rows == 0 { &empty } else { &input }.clone();
        if basis == "model" {
            sampled.sample = Sample::new(&reader, rows, blocks);
        } else if blocks == 1 {
            sampled.sample.between = [rows; 2];
        } else {
            sampled.sample.between = [rows * 7 / 10, rows * 13 / 10];
        }
        (
            sampled.sample.rows,
            sampled.sample.sets[0].distinct,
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
    many.sample.between = many.sample.between.map(|rows| rows * 100);
    let mut regimes = Vec::new();
    for (input, budget) in [(&input, 1 << 30), (&many, admitted_least(&many, 2))] {
        let plan = planned(input, budget);
        assert!(plan.fits());
        let doc = document(&plan, &[BuildPhase::Reading]);
        let regime = &doc["regime"];
        let working = regime["working_bytes"].as_u64().unwrap();
        assert!(working > 0);
        // The threads it takes, beside the two asked.
        let on = &doc["budget"];
        let taken = if budget == 1 << 30 { 2 } else { 1 };
        assert_eq!(
            (&on["threads"], &on["threads_asked"]),
            (&taken.into(), &2.into())
        );
        // The items the ledger holds, by the build's rule, beside the other holders of
        // the stages that hold items.
        let ledger = plan.ledger();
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
        // What it does not hold is in its scratch, with the files of its identifiers.
        let said = &doc["estimate"]["scratch_bytes"]["value"];
        assert!(said.as_u64().unwrap() > scratch, "{doc}");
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
    // says what the rest of the build leaves for the items: what the build's rule gives
    // them of the ledger less the other holders of the stages that hold items, never 0 B.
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
        let resident = resident_bytes(plan.ledger().saturating_sub(others));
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
