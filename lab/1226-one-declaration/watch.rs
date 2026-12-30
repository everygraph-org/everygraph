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
            &["adjacency index being written", "item counts"]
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

/// The stages that one plan declares.
pub(super) struct Plan {
    pub(super) when: &'static str,
    /// Whether it says that nothing that follows is left to count.
    pub(super) counts_all: bool,
    pub(super) stages: Vec<BuildStage>,
}

/// A moment at which the ledger held more than just before and just after: the plan and the
/// stage of it, and what was held.
struct Moment {
    plan: usize,
    stage: &'static str,
    held: Held,
}

struct State {
    held: Held,
    grew: bool,
    plans: Vec<Plan>,
    stage: &'static str,
    seen: Vec<Moment>,
}

/// The ledger of a build that keeps what each purpose held in each stage.
pub(super) struct Watch {
    budget: Arc<Budget>,
    state: Mutex<State>,
}

/// The cuts planned, refused ones too, and those that ask more for a stage that is over.
static CUTS: [std::sync::atomic::AtomicU64; 2] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 2];

impl Watch {
    pub(super) fn new(budget: Arc<Budget>, before: Plan) -> Self {
        let state = State {
            held: Held::new(),
            grew: false,
            plans: vec![before],
            stage: "identifiers",
            seen: Vec::new(),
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
    }

    /// The build comes to `stage`: what it holds then is in that stage.
    pub(super) fn stage(&self, stage: &'static str) {
        let mut state = self.state.lock().unwrap();
        state.note();
        state.stage = stage;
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
            self.seen.push(Moment {
                plan: self.plans.len() - 1,
                stage: self.stage,
                held: held.map(|(&p, &b)| (p, b)).collect(),
            });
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
        *state.held.entry(purpose).or_default() -= bytes;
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
    seen: Vec<Moment>,
    rounding: Rounding,
}

/// What is not in a stage or above it, and by how much.
pub(super) type Why = Vec<(&'static str, u64)>;
/// A moment that its stage does not hold: its plan, its stage, what this lacks, and all.
pub(super) type Missing = (&'static str, &'static str, Why, String);

/// The holders of a stage that share a purpose, what they reserve under, and their most
/// together; `None` when one of them has no most.
struct Group {
    names: Vec<&'static str>,
    purposes: BTreeSet<&'static str>,
    most: Option<u64>,
}

/// The holders of `stage`, those that share a purpose together.
fn groups(stage: &BuildStage) -> Vec<Group> {
    let mut groups: Vec<Group> = Vec::new();
    for need in &stage.needs {
        let mut all = Group {
            names: vec![need.name],
            purposes: purposes(stage.name, need.name).iter().copied().collect(),
            most: if need.elastic { None } else { need.most },
        };
        let (shared, apart): (Vec<_>, Vec<_>) = groups
            .into_iter()
            .partition(|g| !g.purposes.is_disjoint(&all.purposes));
        for group in shared {
            all.names.extend(group.names);
            all.purposes.extend(group.purposes);
            all.most = all.most.zip(group.most).map(|(a, b)| a + b);
        }
        groups = apart;
        groups.push(all);
    }
    groups
}

/// Whether `stage` holds `held`: each purpose in one of its holders, and the holders that share
/// a purpose no more together than their most, but for the pages of the stage's arrays.
fn holds(stage: &BuildStage, held: &Held, rounding: Rounding) -> Result<(), Why> {
    let mut left = held.clone();
    let (mut why, mut over) = (Vec::new(), 0);
    for group in groups(stage) {
        let sum: u64 = group.purposes.iter().filter_map(|p| left.remove(p)).sum();
        let beyond = group.most.map_or(0, |most| sum.saturating_sub(most));
        if beyond > 0 {
            over += beyond;
            why.push((group.names[0], beyond));
        }
    }
    if over <= rounding.most(stage.arrays) {
        why.clear();
    }
    why.extend(left);
    if why.is_empty() { Ok(()) } else { Err(why) }
}

impl Trace {
    /// The moments that their stages do not hold, where the stages are changed by `with` first.
    pub(super) fn check(
        &self,
        with: &dyn Fn(&BuildStage) -> Option<BuildStage>,
    ) -> Result<(), Vec<Missing>> {
        let changed = |s: &BuildStage| with(s).unwrap_or_else(|| s.clone());
        let plans: Vec<Vec<BuildStage>> = (self.plans.iter())
            .map(|plan| plan.stages.iter().map(changed).collect())
            .collect();
        let mut found = Vec::new();
        for Moment { plan, stage, held } in &self.seen {
            let when = self.plans[*plan].when;
            let Some(of) = plans[*plan].iter().find(|s| s.name == *stage) else {
                found.push((when, *stage, vec![("(no such stage)", 0)], String::new()));
                continue;
            };
            if let Err(why) = holds(of, held, self.rounding) {
                let needs: Vec<_> = of.needs.iter().map(|n| (n.name, n.least, n.most)).collect();
                let all = format!("held {held:?}\n      stage {needs:?}");
                found.push((when, *stage, why, all));
            }
        }
        if found.is_empty() { Ok(()) } else { Err(found) }
    }

    /// The moments that an earlier plan does not hold, where that plan said that it counted all.
    pub(super) fn earlier(&self) -> Vec<(&'static str, Why)> {
        let mut found = Vec::new();
        for Moment { plan, stage, held } in &self.seen {
            for before in self.plans[..*plan].iter().filter(|p| p.counts_all) {
                match before.stages.iter().find(|s| s.name == *stage) {
                    None => found.push((*stage, vec![("(no such stage)", 0)])),
                    Some(of) => {
                        if let Err(why) = holds(of, held, self.rounding) {
                            found.push((*stage, why));
                        }
                    }
                }
            }
        }
        found
    }

    /// For each stage that the build came to and each group of its holders, in the last plan it
    /// had there: the most that was held, and the most that is declared.
    pub(super) fn used(&self) -> Vec<(&'static str, Vec<&'static str>, u64, Option<u64>)> {
        let mut used = Vec::new();
        let last = |stage| {
            self.seen
                .iter()
                .filter(|m| m.stage == stage)
                .map(|m| m.plan)
                .max()
        };
        let mut stages: Vec<&'static str> = self.seen.iter().map(|m| m.stage).collect();
        stages.dedup();
        for stage in stages {
            let plan = last(stage).unwrap();
            let Some(of) = self.plans[plan].stages.iter().find(|s| s.name == stage) else {
                continue;
            };
            for group in groups(of) {
                let held = |m: &Moment| -> u64 {
                    group.purposes.iter().filter_map(|p| m.held.get(p)).sum()
                };
                let moments = self.seen.iter().filter(|m| m.stage == stage);
                let most = moments.map(held).max().unwrap_or(0);
                used.push((stage, group.names, most, group.most));
            }
        }
        used
    }

    pub(super) fn purposes(&self) -> BTreeSet<&'static str> {
        self.seen
            .iter()
            .flat_map(|m| m.held.keys().copied())
            .collect()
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
    fn go_on(
        &self,
        when: &'static str,
        counts_all: bool,
        needs: everygraph_ingest::build::BuildNeeds,
    ) {
        self.watch.go_on(Plan {
            when,
            counts_all,
            stages: if needs.apart.is_empty() {
                needs.stages
            } else {
                needs.apart
            },
        });
    }
}

impl everygraph_ingest::build::Progress for Told<'_> {
    fn stage(&self, name: &'static str) {
        self.watch.stage(name);
    }

    fn identifiers(
        &self,
        read: &everygraph_ingest::build::Identifiers<'_>,
    ) -> Result<NonZeroUsize, InsufficientBudget> {
        let threads = self.checkpoint.identifiers(read)?;
        let plan = self.checkpoint.last();
        let needs = read.needs(&self.input.sample, plan.options(), plan.ledger());
        self.go_on("identifiers read", false, needs);
        Ok(threads)
    }

    fn checkpoint(
        &self,
        cut: &everygraph_ingest::build::Cut<'_>,
    ) -> Result<(Resources, everygraph_ingest::build::MappedRows), InsufficientBudget> {
        let went_on = self.checkpoint.checkpoint(cut);
        // A plan may not ask, for a stage that is over, more than the ledger in which it ran.
        let ran = cut.resources();
        let plan = cut.needs(
            ran.threads.get(),
            ran.ledger,
            everygraph_ingest::build::MappedRows::GiveBack,
        );
        let over = plan.apart.iter().take(2);
        let arrays = |stage: &BuildStage| self.watch.budget.pages().rounding().most(stage.arrays);
        let least = |stage: &BuildStage| stage.needs.iter().map(|n| n.least).sum::<u64>();
        for stage in over.filter(|s| least(s) + arrays(s) > ran.ledger) {
            println!(
                "ASKS MORE for {}: {:?} in {}",
                stage.name, stage.needs, ran.ledger
            );
            CUTS[1].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        CUTS[0].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let (resources, rows) = went_on?;
        let mut needs = cut.needs(resources.threads.get(), resources.ledger, rows);
        if !cut.counts_all() {
            // What follows is only counted at the least: its holders are open.
            for stage in needs
                .apart
                .iter_mut()
                .filter(|s| s.name.starts_with("in: "))
            {
                for need in &mut stage.needs {
                    need.most = None;
                }
            }
        }
        self.go_on("cut", cut.counts_all(), needs);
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
        self.go_on("cut of the in-adjacency", true, needs);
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
            counts_all: false,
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
        build(
            &reader,
            plan.options(),
            &memory,
            &MemoryScratch,
            sink,
            &told,
        )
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
pub(super) fn at_its_least(
    text: &[u8],
    block: usize,
    input: &BuildInput,
    host: Host,
) -> (u64, Ended) {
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
    let (mut builds, mut moments, mut told_twice) = (0, 0, 0);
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
                told_twice += u32::from(trace.plans.iter().rev().skip(1).any(|p| p.counts_all));
                for (stage, why) in trace.earlier() {
                    let what: Vec<_> = why.iter().map(|w| w.0).collect();
                    let entry = found
                        .entry(format!(
                            "an earlier plan that counted all / {stage}: {what:?}"
                        ))
                        .or_insert_with(|| (0, format!("{why:?} at {budget} {host:?} {case:?}")));
                    entry.0 += 1;
                }
                let mut keys = BTreeSet::new();
                for (when, stage, why, all) in trace.check(&|_| None).err().unwrap_or_default() {
                    let what: Vec<_> = why.iter().map(|w| w.0).collect();
                    let key = format!("{when} / {stage}: {what:?}");
                    if !keys.insert(key.clone()) {
                        continue;
                    }
                    let entry = found.entry(key).or_insert_with(|| {
                        (
                            0,
                            format!("{why:?} at {budget} {host:?} {case:?}\n      {all}"),
                        )
                    });
                    entry.0 += 1;
                }
            }
            drop(ended);
        }
    }
    println!("{builds} builds, {moments} moments, {told_twice} with two plans that count all");
    println!("cuts, and those that ask more for a stage that is over: {CUTS:?}");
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
        let as_it_is = trace.check(&|_| None).err().unwrap_or_default();
        for missing in &as_it_is {
            let names: Vec<_> = missing.2.iter().map(|w| w.0).collect();
            *wrong
                .entry(format!("{} / {}: {names:?}", missing.0, missing.1))
                .or_insert(0) += 1;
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
                    let lacks = term.map_or_else(
                        || {
                            let mut none = stage.clone();
                            none.needs.clear();
                            none
                        },
                        |name| without(stage, name),
                    );
                    let others = last
                        .stages
                        .iter()
                        .filter(|s| s.name != stage.name)
                        .map(held);
                    let by_budget = others.max().unwrap_or(0).max(held(&lacks)) < held(largest);
                    let found = trace.check(&|s| {
                        (s.name == stage.name).then(|| match term {
                            Some(name) => without(s, name),
                            None => lacks.clone(),
                        })
                    });
                    // The bytes that are not held, so that a moment that is short as it is counts too.
                    let short = |all: &[Missing]| -> u64 {
                        all.iter().flat_map(|m| m.2.iter().map(|w| w.1)).sum()
                    };
                    let by_stages = short(&found.err().unwrap_or_default()) > short(&as_it_is);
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
    let host = Host {
        cores: 2,
        paged: false,
    };
    let Ended::Done(trace) = watched(&text, case.block, &input, host, 42_503_784) else {
        panic!()
    };
    for (k, plan) in trace.plans.iter().enumerate() {
        println!("{k} {}", plan.when);
        for stage in &plan.stages {
            let needs: Vec<_> = stage
                .needs
                .iter()
                .map(|n| (n.name, n.least, n.most))
                .collect();
            println!("   {} {needs:?}", stage.name);
        }
    }
    for moment in &trace.seen {
        println!("{} {} {:?}", moment.plan, moment.stage, moment.held);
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
                            let missing = trace.check(&|_| None).err().unwrap_or_default();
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

/// How the declared most of each holder stands to what was held, stage by stage: in how many
/// builds the two are equal, in how many less was held and how little, and in how many nothing.
#[test]
fn lab_1226_what_is_declared_and_not_held() {
    let cases: u32 = std::env::var("LAB_CASES").map_or(40, |n| n.parse().unwrap());
    let most: u64 = std::env::var("LAB_ROWS").map_or(4_000, |n| n.parse().unwrap());
    let mut runner = proptest::test_runner::TestRunner::deterministic();
    #[derive(Default)]
    struct Row {
        builds: u32,
        zero: u32,
        equal: u32,
        less: u32,
        more: u32,
        never: u32,
        ratios: Vec<f64>,
        open: u32,
    }
    let mut rows: BTreeMap<(String, String), Row> = BTreeMap::new();
    let mut builds = 0;
    for k in 0..cases {
        let mut case = inputs().new_tree(&mut runner).unwrap().current();
        case.rows = case.rows.min(most);
        let host = Host {
            cores: if k % 2 == 0 { 1 } else { case.cores },
            paged: false,
        };
        let (text, input) = case.input();
        let (budget, ended) = at_its_least(&text, case.block, &input, host);
        let roomy = watched(&text, case.block, &input, host, budget * 2);
        for (at, ended) in [("least", ended), ("twice", roomy)] {
            let Ended::Done(trace) = ended else {
                println!("not done: {case:?}");
                continue;
            };
            builds += 1;
            for (stage, names, held, most) in trace.used() {
                let row = rows
                    .entry((format!("{stage} ({at})"), names.join(" + ")))
                    .or_default();
                row.builds += 1;
                match most {
                    None => row.open += 1,
                    Some(0) if held == 0 => row.zero += 1,
                    Some(most) if held == most => row.equal += 1,
                    Some(most) if held > most => row.more += 1,
                    Some(_) if held == 0 => row.never += 1,
                    Some(most) => {
                        row.less += 1;
                        row.ratios.push(held as f64 / most as f64);
                    }
                }
            }
        }
    }
    println!("{builds} builds of at most {most} rows");
    println!(
        "| stage | holder | builds | 0 and 0 | equal | less (least, median ratio) | none held | more | no most |"
    );
    for ((stage, name), mut row) in rows {
        row.ratios.sort_by(f64::total_cmp);
        let (low, mid) = match row.ratios.len() {
            0 => (0.0, 0.0),
            n => (row.ratios[0], row.ratios[n / 2]),
        };
        println!(
            "| {stage} | {name} | {} | {} | {} | {} ({low:.4}, {mid:.4}) | {} | {} | {} |",
            row.builds, row.zero, row.equal, row.less, row.never, row.more, row.open
        );
    }
}

/// A path of names of one length: the stages of each plan at the budgets named, and how each
/// build ends.
#[test]
fn lab_1226_long_names() {
    use everygraph_ingest::build::{BuildOptions, GraphOptions};
    let of = |name: &str, or: u64| std::env::var(name).map_or(or, |n| n.parse().unwrap());
    let (rows, len) = (of("LAB_ROWS", 2_000_000), of("LAB_LEN", 60) as usize);
    // The digits of a permutation, so that the order of the names is not that of the rows.
    let name = |i: u64| {
        let mixed = (i + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        format!("{:x<len$}", format!("{mixed:016x}"))
    };
    let mut text = Vec::with_capacity(rows as usize * (2 * len + 2));
    for i in 0..rows {
        text.extend_from_slice(name(i).as_bytes());
        text.push(b'\t');
        text.extend_from_slice(name(i + 1).as_bytes());
        text.push(b'\n');
    }
    let options = BuildOptions::new(GraphOptions::default(), threads(1));
    let block = 1 << 20;
    let input = input_of(&text, block, options);
    let mut budget = admitted_least(&input, HOST);
    loop {
        let (said, trace) = match watched(&text, block, &input, HOST, budget) {
            Ended::Named(needs, trace) => (format!("names {needs}"), trace),
            Ended::Done(trace) => ("done".to_owned(), trace),
            Ended::Failed(e, trace) => (format!("FAILED {e}"), trace),
        };
        println!("{budget}: {said}");
        for plan in &trace.plans {
            println!("  {}", plan.when);
            for stage in &plan.stages {
                let needs: Vec<_> = stage.needs.iter().map(|n| (n.name, n.least)).collect();
                let sum: u64 = stage.needs.iter().map(|n| n.least).sum();
                println!("    {} {sum} {needs:?}", stage.name);
            }
        }
        for (stage, names, held, most) in trace.used() {
            println!("    held in {stage}: {names:?} {held} of {most:?}");
        }
        match said
            .strip_prefix("names ")
            .map(|n| n.parse::<u64>().unwrap())
        {
            Some(needs) if needs > budget => budget = needs,
            _ => break,
        }
    }
}
