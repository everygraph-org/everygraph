// SPDX-License-Identifier: Apache-2.0 OR MIT

//! PROTOTYPE of #1226: a ledger that knows the plan. Each reservation of a build is compared
//! with the stages that the build's last plan declares: some stage, no earlier than the last
//! one, must hold all that is held now, each purpose in one of its holders.

use std::collections::{BTreeMap, BTreeSet};

use everygraph_ingest::build::BuildStage;

use proptest::strategy::ValueTree as _;

use super::*;

/// The purposes that a holder reserves under, in the stage `stage`.
fn purposes(stage: &str, holder: &str) -> &'static [&'static str] {
    const DICTIONARY: &[&str] = &[
        "id dictionary hash function",
        "id dictionary dense bitmap",
        "id dictionary prefix index",
        "identifier sets",
        // The block buffers that a set reads its sections through.
        "id dictionary read buffer",
    ];
    match (stage, holder) {
        ("identifiers", "identifier dictionary") => &[
            // Once a set is read, those of the next one: the working set is no less.
            "text blocks in flight",
            "the values of the blocks",
            "id dictionary distinct keys",
            "id dictionary sample",
            "id dictionary write buffers",
            "id dictionary scatter",
            "id dictionary order bucket",
            "id dictionary read buffer",
            "id dictionary part table",
            "id dictionary renumbering",
            "id dictionary check",
            "id dictionary hash function",
            "id dictionary dense bitmap",
            "id dictionary prefix index",
            "identifier sets",
        ],
        (_, "identifier dictionary") => DICTIONARY,
        (_, "text blocks in flight") => &["text blocks in flight"],
        (_, "Parquet pages in flight") => &["Parquet pages in flight"],
        (_, "block digests") => &["block digests", "column names", "Parquet table"],
        (_, "scratch held in memory") => &["scratch held in memory"],
        (_, "block tallies") => &["block tallies"],
        (_, "mapped rows") => &["mapped rows"],
        (_, "item counts") => &["item counts", "item targets"],
        // The counts are given back once the index has their room.
        ("filling", "index") | ("in: filling", "index") => {
            &["adjacency index being written", "item counts", "item targets"]
        }
        (_, "index") => &["adjacency index being written"],
        (_, "bucket directory") => &["bucket directory"],
        (_, "spill buffers") => &["spill buffers"],
        (_, "edge items") => &["resident targets", "resident sources", "scatter table"],
        (_, "list buffers") => &[
            "adjacency statistics",
            "multiplicities buffer",
            "column buffers",
            "spill reader",
            "the values of the blocks",
        ],
        (_, "lists being finished") => &[
            "bucket being finished",
            "buckets being finished",
            "spilled targets",
            "spilled sources",
            "spilled round",
            // Of each bucket.
            "adjacency index being written",
            // The items that stay in memory until their lists are finished.
            "resident targets",
            "resident sources",
            // One at a time, once the lists are written.
            "events section",
            "graph digest",
            "adjacency index",
            "dictionary copy",
        ],
        (_, "held from the out-adjacency") => &[
            "block digests",
            "column names",
            "Parquet table",
            "scratch held in memory",
            "adjacency statistics",
            "id dictionary hash function",
            "id dictionary dense bitmap",
            "id dictionary prefix index",
            "identifier sets",
        ],
        (_, "out-adjacency") => &["out-adjacency", "adjacency index"],
        (_, "out-lists in flight") => &["out-lists in flight"],
        (_, "graph identity") => &[
            "graph digest",
            "adjacency index",
            "dictionary copy",
            "the values of the blocks",
        ],
        _ => &[],
    }
}

/// What is held, by purpose.
type Held = BTreeMap<&'static str, u64>;

/// The plan of one moment, and how a page backend rounds an array.
pub(super) struct Plan {
    pub(super) when: &'static str,
    pub(super) stages: Vec<BuildStage>,
}

#[derive(Default)]
struct State {
    held: Held,
    grew: bool,
    plans: Vec<Plan>,
    /// Each moment at which the ledger held more than just before and just after, with the plan
    /// of that moment.
    seen: Vec<(usize, Held)>,
}

/// The ledger of a build that keeps what each purpose held.
pub(super) struct Watch {
    budget: Arc<Budget>,
    state: Mutex<State>,
}

impl Watch {
    pub(super) fn new(budget: Arc<Budget>, before: Plan) -> Self {
        let state = State {
            plans: vec![before],
            ..State::default()
        };
        Self {
            budget,
            state: Mutex::new(state),
        }
    }

    /// The build goes on with `plan`.
    pub(super) fn go_on(&self, plan: Plan) {
        let mut state = self.state.lock().unwrap();
        state.note();
        state.plans.push(plan);
        state.grew = true;
    }

    pub(super) fn trace(&self) -> Trace {
        let mut state = self.state.lock().unwrap();
        state.note();
        Trace {
            plans: std::mem::take(&mut state.plans),
            seen: std::mem::take(&mut state.seen),
            rounding: self.budget.pages().rounding(),
        }
    }
}

impl State {
    fn note(&mut self) {
        if std::mem::take(&mut self.grew) {
            let held = self.held.iter().filter(|h| *h.1 > 0);
            let held = held.map(|(&p, &b)| (p, b)).collect();
            self.seen.push((self.plans.len() - 1, held));
        }
    }
}

impl MemoryAccountant for Watch {
    fn try_reserve(
        &self,
        purpose: &'static str,
        kind: MemoryKind,
        bytes: u64,
    ) -> Result<(), InsufficientBudget> {
        let mut state = self.state.lock().unwrap();
        self.budget.try_reserve(purpose, kind, bytes)?;
        *state.held.entry(purpose).or_default() += bytes;
        state.grew |= bytes > 0;
        Ok(())
    }

    fn release(&self, purpose: &'static str, kind: MemoryKind, bytes: u64) {
        let mut state = self.state.lock().unwrap();
        if bytes > 0 {
            state.note();
        }
        self.budget.release(purpose, kind, bytes);
        let held = state.held.entry(purpose).or_default();
        assert!(*held >= bytes, "{purpose}: {held} held, {bytes} given back");
        *held -= bytes;
    }

    fn available(&self) -> u64 {
        self.budget.available()
    }

    fn pages(&self) -> Pages {
        self.budget.pages()
    }
}

/// What a build held, moment by moment, and its plans.
pub(super) struct Trace {
    pub(super) plans: Vec<Plan>,
    seen: Vec<(usize, Held)>,
    rounding: Rounding,
}

/// Why a stage does not hold a moment: what is not in it or above it, and by how much.
pub(super) type Why = Vec<(&'static str, u64)>;
/// A moment that no stage holds: its plan, the stage nearest to it, what this lacks, and all.
pub(super) type Missing = (&'static str, &'static str, Why, String);

/// Whether `stage` holds `held`: each purpose in one of its holders, and the holders that share
/// a purpose no more together than their most, but for the pages of the stage's arrays.
fn holds(stage: &BuildStage, held: &Held, rounding: Rounding) -> Result<(), Why> {
    // The holders that share a purpose, together.
    let mut groups: Vec<(Vec<&'static str>, BTreeSet<&'static str>, Option<u64>)> = Vec::new();
    for need in &stage.needs {
        let own: BTreeSet<_> = purposes(stage.name, need.name).iter().copied().collect();
        let most = if need.elastic { None } else { need.most };
        let mut all = (vec![need.name], own, most);
        let (shared, apart): (Vec<_>, Vec<_>) =
            groups.into_iter().partition(|g| !g.1.is_disjoint(&all.1));
        for group in shared {
            all.0.extend(group.0);
            all.1.extend(group.1);
            all.2 = all.2.zip(group.2).map(|(a, b)| a + b);
        }
        groups = apart;
        groups.push(all);
    }
    let mut left = held.clone();
    let (mut why, mut over) = (Vec::new(), 0);
    for (names, own, most) in groups {
        let sum: u64 = own.iter().filter_map(|p| left.remove(p)).sum();
        let beyond = most.map_or(0, |most| sum.saturating_sub(most));
        if beyond > 0 {
            over += beyond;
            why.push((names[0], beyond));
        }
    }
    if over <= rounding.most(stage.arrays) {
        why.clear();
    }
    why.extend(left);
    if why.is_empty() { Ok(()) } else { Err(why) }
}

impl Trace {
    /// The first moment that no stage holds, with the plan of it and what the stage nearest to
    /// it lacks, where the stages are changed by `with` first.
    pub(super) fn check(
        &self,
        with: &dyn Fn(usize, &BuildStage) -> Option<BuildStage>,
    ) -> Result<(), Vec<Missing>> {
        let plans: Vec<Vec<BuildStage>> = (self.plans.iter().enumerate())
            .map(|(k, plan)| {
                let stages = plan.stages.iter();
                stages.map(|s| with(k, s).unwrap_or_else(|| s.clone())).collect()
            })
            .collect();
        let (mut of, mut at) = (usize::MAX, 0);
        let mut found = Vec::new();
        for (plan, held) in &self.seen {
            if *plan != of {
                (of, at) = (*plan, 0);
            }
            let stages = &plans[of];
            let mut whys = Vec::new();
            let next = (at..stages.len()).find(|&s| match holds(&stages[s], held, self.rounding) {
                Ok(()) => true,
                Err(why) => {
                    whys.push((stages[s].name, why));
                    false
                }
            });
            match next {
                Some(next) => at = next,
                None => {
                    let lacks = |why: &Why| why.iter().map(|w| w.1).sum::<u64>();
                    let nearest = whys.into_iter().min_by_key(|(_, why)| lacks(why));
                    let (stage, why) = nearest.unwrap_or(("none", Vec::new()));
                    let of_stage = stages.iter().find(|s| s.name == stage);
                    let of_stage: Vec<_> = of_stage
                        .map(|s| s.needs.iter().map(|n| (n.name, n.least, n.most)).collect())
                        .unwrap_or_default();
                    let all = format!("held {held:?}\n      stage {of_stage:?}");
                    found.push((self.plans[of].when, stage, why, all));
                }
            }
        }
        if found.is_empty() { Ok(()) } else { Err(found) }
    }

    pub(super) fn purposes(&self) -> BTreeSet<&'static str> {
        self.seen.iter().flat_map(|(_, h)| h.keys().copied()).collect()
    }

    pub(super) fn moments(&self) -> usize {
        self.seen.len()
    }
}

/// The checkpoint, that tells the ledger each plan the build goes on with.
struct Told<'a> {
    checkpoint: &'a planner::Checkpoint<'a>,
    watch: &'a Watch,
    input: &'a BuildInput,
}

impl Told<'_> {
    fn go_on(&self, when: &'static str, needs: everygraph_ingest::build::BuildNeeds) {
        self.watch.go_on(Plan {
            when,
            stages: if needs.apart.is_empty() { needs.stages } else { needs.apart },
        });
    }
}

impl everygraph_ingest::build::Progress for Told<'_> {
    fn identifiers(
        &self,
        read: &everygraph_ingest::build::Identifiers<'_>,
    ) -> Result<NonZeroUsize, InsufficientBudget> {
        let threads = self.checkpoint.identifiers(read)?;
        let plan = self.checkpoint.last();
        let needs = read.needs(&self.input.sample, plan.options(), plan.ledger());
        self.go_on("identifiers read", needs);
        Ok(threads)
    }

    fn checkpoint(
        &self,
        cut: &everygraph_ingest::build::Cut<'_>,
    ) -> Result<(Resources, everygraph_ingest::build::MappedRows), InsufficientBudget> {
        let (resources, rows) = self.checkpoint.checkpoint(cut)?;
        let mut needs = cut.needs(resources.threads.get(), resources.ledger, rows);
        if !cut.counts_all() {
            // What follows is only counted at the least: its holders are open.
            for stage in needs.apart.iter_mut().filter(|s| s.name.starts_with("in: ")) {
                for need in &mut stage.needs {
                    need.most = None;
                }
            }
        }
        self.go_on("cut", needs);
        Ok((resources, rows))
    }

    fn transposition(
        &self,
        cut: &everygraph_ingest::build::Transposition<'_>,
    ) -> Result<Resources, InsufficientBudget> {
        let resources = self.checkpoint.transposition(cut)?;
        let mut needs = cut.needs(resources.threads.get(), resources.ledger);
        for stage in &mut needs.stages {
            stage.name = match stage.name {
                "reading" => "in: reading",
                "counting" => "in: counting",
                "filling" => "in: filling",
                "writing" => "in: writing",
                _ => "in: sealing",
            };
        }
        self.go_on("cut of the in-adjacency", needs);
        Ok(resources)
    }
}

/// How a build of `text` in `budget` ends, and what it held.
pub(super) enum Ended {
    Done(Trace),
    /// Refused, naming this budget.
    Named(u64, Trace),
    Failed(String, Trace),
}

pub(super) fn watched(
    text: &[u8],
    block: usize,
    input: &BuildInput,
    host: Host,
    budget: u64,
) -> Ended {
    use everygraph_ingest::build::{Silent, build, needs};
    use everygraph_ingest::hooks::open_with_chunk;
    use everygraph_ingest::ids::MemoryScratch;
    let m = host.machine();
    let plan = planner::build(input, &m, &request(budget, Force::default())).unwrap();
    assert!(plan.fits(), "at {budget}");
    let root = planner::process_ledger(budget, host.pages()).unwrap();
    let (plan, claim) = plan.admit(&root).unwrap();
    let rounding = m.pages;
    let before = needs(&input.sample, plan.options(), plan.ledger(), rounding);
    let watch = Arc::new(Watch::new(
        Arc::clone(&claim),
        Plan {
            when: "before the read",
            stages: before.apart,
        },
    ));
    let memory = Memory::from(Arc::clone(&watch));
    let reader = open_with_chunk(MemorySource::new(text), &text_options(text), block).unwrap();
    let checkpoint = planner::Checkpoint::new(&plan, &claim, &Silent);
    let told = Told {
        checkpoint: &checkpoint,
        watch: &watch,
        input,
    };
    let built = par::with_threads(threads(1), || {
        let sink = MemorySource::new(Vec::new());
        build(&reader, plan.options(), &memory, &MemoryScratch, sink, &told)
            .and_then(|unfinished| unfinished.commit(Provenance::default()))
            .map(drop)
    })
    .unwrap();
    let trace = watch.trace();
    if checkpoint.replanned() {
        println!("REPLANNED at {budget}");
    }
    match (built, checkpoint.refusal()) {
        (Ok(()), _) => Ended::Done(trace),
        (Err(_), Some(refusal)) => {
            let doc = json(&refusal.to_json());
            Ended::Named(doc["needs_bytes"].as_u64().unwrap(), trace)
        }
        (Err(e), None) => Ended::Failed(e.to_string(), trace),
    }
}

/// The least budget that the build of `input` completes in, as its refusals name it, and what
/// it held there.
pub(super) fn at_its_least(text: &[u8], block: usize, input: &BuildInput, host: Host) -> (u64, Ended) {
    let mut budget = admitted_least(input, host);
    loop {
        match watched(text, block, input, host, budget) {
            Ended::Named(needs, _) if needs > budget => budget = needs,
            ended => return (budget, ended),
        }
    }
}

/// `stage` without its holder `name`.
fn without(stage: &BuildStage, name: &str) -> BuildStage {
    let mut stage = stage.clone();
    stage.needs.retain(|need| need.name != name);
    stage
}

const HOST: Host = Host {
    cores: 1,
    paged: false,
};

/// What today's `dev` declares, against what its builds hold.
#[test]
fn lab_1226_what_no_stage_holds() {
    let cases: u32 = std::env::var("LAB_CASES").map_or(40, |n| n.parse().unwrap());
    let mut runner = proptest::test_runner::TestRunner::deterministic();
    let mut found: BTreeMap<String, (u32, String)> = BTreeMap::new();
    let mut names = BTreeSet::new();
    let (mut builds, mut moments) = (0, 0);
    for k in 0..cases {
        let mut case = inputs().new_tree(&mut runner).unwrap().current();
        case.rows = case.rows.min(4_000);
        for paged in [false, true] {
            let host = Host {
                cores: if k % 2 == 0 { 1 } else { case.cores },
                paged,
            };
            let (text, input) = case.input();
            let (budget, ended) = at_its_least(&text, case.block, &input, host);
            for budget in [budget, budget * 2, 1 << 30] {
                let ended = if budget == 0 {
                    continue;
                } else {
                    watched(&text, case.block, &input, host, budget)
                };
                builds += 1;
                let trace = match ended {
                    Ended::Done(trace) => trace,
                    Ended::Named(needs, trace) => {
                        println!("named {needs} at {budget}: {case:?}");
                        trace
                    }
                    Ended::Failed(e, trace) => {
                        println!("FAILED at {budget}: {e}: {case:?}");
                        trace
                    }
                };
                moments += trace.moments();
                names.extend(trace.purposes());
                let mut keys = BTreeSet::new();
                for (when, stage, why, all) in trace.check(&|_, _| None).err().unwrap_or_default() {
                    let what: Vec<_> = why.iter().map(|w| w.0).collect();
                    let key = format!("{when} / {stage}: {what:?}");
                    if !keys.insert(key.clone()) {
                        continue;
                    }
                    let entry = found
                        .entry(key)
                        .or_insert_with(|| (0, format!("{why:?} at {budget} {host:?} {case:?}\n      {all}")));
                    entry.0 += 1;
                }
            }
            drop(ended);
        }
    }
    println!("{builds} builds, {moments} moments");
    println!("purposes: {names:#?}");
    for (what, (times, first)) in found {
        println!("{times:5} {what}\n      {first}");
    }
}

/// For each holder of each stage, and for each stage: in how many builds it holds something from
/// the cut on, in how many the budget named at the last cut changes without it, and in how many
/// a check of what is held against the stages sees that it is missing.
#[test]
fn lab_1226_who_sees_a_term_that_is_missing() {
    let cases: u32 = std::env::var("LAB_CASES").map_or(40, |n| n.parse().unwrap());
    let most: u64 = std::env::var("LAB_ROWS").map_or(4_000, |n| n.parse().unwrap());
    let mut runner = proptest::test_runner::TestRunner::deterministic();
    // Stage, holder: builds, seen by the budget, seen by the stages.
    let mut seen: BTreeMap<(usize, &str, &str), [u32; 3]> = BTreeMap::new();
    let (mut builds, mut wrong, mut decides) = (0, BTreeMap::new(), BTreeMap::new());
    for _ in 0..cases {
        let mut case = inputs().new_tree(&mut runner).unwrap().current();
        case.rows = case.rows.min(most);
        let (text, input) = case.input();
        let (_, ended) = at_its_least(&text, case.block, &input, HOST);
        let Ended::Done(trace) = ended else {
            println!("not done: {case:?}");
            continue;
        };
        builds += 1;
        // What is missing as it is, so that a term is not counted as seen for it.
        let as_it_is = trace.check(&|_, _| None).err().unwrap_or_default();
        for missing in &as_it_is {
            let names: Vec<_> = missing.2.iter().map(|w| w.0).collect();
            *wrong.entry(format!("{} / {}: {names:?}", missing.0, missing.1)).or_insert(0) += 1;
        }
        let held = |stage: &BuildStage| stage.needs.iter().map(|n| n.least).sum::<u64>();
        let last = trace.plans.last().unwrap();
        let largest = last.stages.iter().max_by_key(|s| held(s)).unwrap();
        *decides.entry(largest.name).or_insert(0) += 1;
        let of_cut = |plan: &Plan| plan.when.starts_with("cut");
        let mut at = 0;
        for plan in trace.plans.iter().filter(|p| of_cut(p)) {
            for stage in &plan.stages {
                // The transposition's own cut says what its stages hold.
                if stage.name.starts_with("in: ") != (plan.when != "cut") {
                    continue;
                }
                at += 1;
                let needs = stage.needs.iter().filter(|n| n.least > 0 || n.elastic);
                let terms = needs.map(|n| Some(n.name)).chain([None]);
                for term in terms {
                    // The dictionary's stage is over at the cut: another experiment.
                    if stage.name == "identifiers" {
                        continue;
                    }
                    let lacks = term.map_or_else(
                        || {
                            let mut none = stage.clone();
                            none.needs.clear();
                            none
                        },
                        |name| without(stage, name),
                    );
                    let others = last.stages.iter().filter(|s| s.name != stage.name).map(held);
                    let by_budget = others.max().unwrap_or(0).max(held(&lacks)) < held(largest);
                    let found = trace.check(&|k, s| {
                        (of_cut(&trace.plans[k]) && s.name == stage.name).then(|| lacks.clone())
                    });
                    let by_stages = found.err().unwrap_or_default().len() > as_it_is.len();
                    let counts = seen.entry((at, stage.name, term.unwrap_or("(all of it)")));
                    let counts = counts.or_default();
                    counts[0] += 1;
                    counts[1] += u32::from(by_budget);
                    counts[2] += u32::from(by_stages);
                }
            }
        }
    }
    println!("{builds} builds of at most {most} rows; the stage that decides: {decides:?}");
    println!("as it is: {wrong:#?}");
    println!("| stage | holder | builds | the budget sees it | the stages see it |");
    for ((_, stage, need), [all, budget, stages]) in seen {
        println!("| {stage} | {need} | {all} | {budget} | {stages} |");
    }
}

/// One input, plan by plan.
#[test]
fn lab_1226_debug() {
    let case = Case {
        rows: 168,
        nodes: 93_525,
        block: 46_972,
        directed: true,
        in_adjacency: false,
        names: Names::Types,
        shape: InputShape {
            weight: true,
            hubs: Some(Hubs::Out),
            duplicates: everygraph_ingest::build::Duplicates::Collapse,
            ..InputShape::PLAIN
        },
        cores: 2,
    };
    let (text, input) = case.input();
    println!("{:?}", input.sample);
    let host = Host { cores: 2, paged: false };
    let Ended::Done(trace) = watched(&text, case.block, &input, host, 42_503_784) else {
        panic!()
    };
    for (k, plan) in trace.plans.iter().enumerate() {
        println!("{k} {}", plan.when);
        for stage in &plan.stages {
            let needs: Vec<_> = stage.needs.iter().map(|n| (n.name, n.least, n.most)).collect();
            println!("   {} {needs:?}", stage.name);
        }
    }
    for (plan, held) in &trace.seen {
        println!("{plan} {held:?}");
    }
}

/// Many small sets of integers, then a large one: is each budget that a refusal names enough?
#[test]
fn lab_1226_many_types() {
    use everygraph_ingest::build::{BuildOptions, GraphOptions};
    for (types, rows, block) in [
        (1_u32, 100_000_u32, 64_usize << 10),
        (62, 20_000, 64 << 10),
        (62, 100_000, 64 << 10),
        (62, 300_000, 64 << 10),
    ] {
        for name in ["n".to_owned(), format!("n{}", "x".repeat(200))] {
            let mut text = b"source_type source target_type target\n".to_vec();
            for t in 0..types {
                text.extend_from_slice(format!("a{t:02} 1 a{t:02} 2\n").as_bytes());
            }
            for i in 0..rows {
                text.extend_from_slice(format!("z {name}{i} z {name}{}\n", i + 1).as_bytes());
            }
            let options = BuildOptions::new(GraphOptions::default(), threads(1));
            let input = input_of(&text, block, options);
            let name = name.len();
            for paged in [false, true] {
                let host = Host { cores: 1, paged };
                let mut budget = admitted_least(&input, host);
                let mut said = vec![budget];
                let how = loop {
                    match watched(&text, block, &input, host, budget) {
                        Ended::Named(needs, _) if needs > budget => {
                            budget = needs;
                            said.push(needs);
                        }
                        Ended::Named(needs, _) => break format!("NAMED {needs} AGAIN"),
                        Ended::Failed(e, _) => break format!("FAILED {e}"),
                        Ended::Done(trace) => {
                            let missing = trace.check(&|_, _| None).err().unwrap_or_default();
                            let missing = missing.into_iter().map(|m| (m.0, m.1, m.2));
                            break format!("done, {:?}", missing.collect::<Vec<_>>());
                        }
                    }
                };
                println!("{types} types, {rows} of {name}, {host:?}: {said:?} {how}");
            }
        }
    }
}
