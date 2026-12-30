// SPDX-License-Identifier: Apache-2.0 OR MIT

//! PROTOTYPE of #1226: builds of random inputs in the ledger of the tests, whose plans tell it each
//! table that comes in force: as they are, with a fault in each row, and with a fault in the run.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::Ordering::Relaxed;

use everygraph_core::stage::{FAULT, How, Row, Table};
use everygraph_ingest::build::{BuildNeeds, Cut, Identifiers, MappedRows, Progress, Transposition};
use proptest::strategy::ValueTree as _;

use super::*;

#[path = "ledger.rs"]
mod ledger;

use ledger::{Fault, Ledger, Rooms, Seen, never, rooms};

/// What changes a table.
type Wrong<'a> = dyn Fn(&mut Table) + Sync + 'a;

/// The checkpoint, that tells the ledger each plan the build goes on with.
struct Told<'a> {
    checkpoint: &'a planner::Checkpoint<'a>,
    ledger: &'a Ledger,
    input: &'a BuildInput,
    wrong: &'a Wrong<'a>,
}

impl Told<'_> {
    fn declare(&self, needs: BuildNeeds) {
        let mut table = needs.table.unwrap();
        (self.wrong)(&mut table);
        self.ledger.declare(table);
    }
}

impl Progress for Told<'_> {
    fn identifiers(&self, read: &Identifiers<'_>) -> Result<NonZeroUsize, InsufficientBudget> {
        if std::env::var_os("LAB_TRACE").is_some() {
            println!("read: {read:?} exact {}", self.ledger.exact());
        }
        let threads = self.checkpoint.identifiers(read)?;
        let plan = self.checkpoint.last();
        self.declare(read.needs(&self.input.sample, plan.options(), plan.ledger()));
        Ok(threads)
    }

    fn checkpoint(&self, cut: &Cut<'_>) -> Result<(Resources, MappedRows), InsufficientBudget> {
        let (resources, rows) = self.checkpoint.checkpoint(cut)?;
        self.declare(cut.needs(resources.threads.get(), resources.ledger, rows));
        Ok((resources, rows))
    }

    fn transposition(&self, cut: &Transposition<'_>) -> Result<Resources, InsufficientBudget> {
        self.checkpoint.transposition(cut)
    }
}

/// How a build ends, and what it held.
struct Run {
    ended: Ended,
    seen: Vec<Seen>,
}

enum Ended {
    Done,
    /// Refused by a checkpoint, naming this budget.
    Named(u64),
    /// Refused in the middle.
    Failed(String),
}

/// An input, and the host it is built on.
struct Built {
    text: Vec<u8>,
    block: usize,
    input: BuildInput,
    host: Host,
}

impl Built {
    /// A build in `budget`, where each table that comes in force is changed by `wrong`; with
    /// `exact`, after one that tells what the passes find, each pass has the room of its rows and no
    /// more.
    fn run(&self, budget: u64, exact: bool, wrong: &Wrong<'_>) -> Run {
        let told = exact.then(|| self.run_in(budget, None, wrong));
        self.run_in(budget, told.map(|run| rooms(&run.seen)), wrong)
    }

    fn run_in(&self, budget: u64, exact: Option<Rooms>, wrong: &Wrong<'_>) -> Run {
        use everygraph_ingest::build::{Silent, build, needs};
        use everygraph_ingest::hooks::open_with_chunk;
        use everygraph_ingest::ids::MemoryScratch;
        let (input, text) = (&self.input, &self.text[..]);
        let m = self.host.machine();
        let plan = planner::build(input, &m, &request(budget, Force::default())).unwrap();
        assert!(plan.fits(), "at {budget}");
        let root = planner::process_ledger(budget, self.host.pages()).unwrap();
        let (plan, claim) = plan.admit(&root).unwrap();
        let ledger = Arc::new(Ledger::new(Arc::clone(&claim), exact));
        let checkpoint = planner::Checkpoint::new(&plan, &claim, &Silent);
        let told = Told {
            checkpoint: &checkpoint,
            ledger: &ledger,
            input,
            wrong,
        };
        told.declare(needs(&input.sample, plan.options(), plan.ledger(), m.pages));
        let memory = Memory::from(Arc::clone(&ledger));
        let reader =
            open_with_chunk(MemorySource::new(text), &text_options(text), self.block).unwrap();
        let run = std::panic::AssertUnwindSafe(|| {
            par::with_threads(threads(1), || {
                let sink = MemorySource::new(Vec::new());
                let options = plan.options();
                let built = build(&reader, options, &memory, &MemoryScratch, sink, &told);
                built
                    .and_then(|unfinished| unfinished.commit(Provenance::default()))
                    .map(drop)
            })
        });
        let Ok(built) = std::panic::catch_unwind(run) else {
            // An assertion of the engine or of the build saw it.
            let (ended, seen) = (Ended::Failed("asserted".into()), ledger.seen());
            return Run { ended, seen };
        };
        let ended = match (built.unwrap(), checkpoint.refusal()) {
            (Ok(()), _) => Ended::Done,
            (Err(_), Some(refusal)) => {
                let doc = json(&refusal.to_json());
                Ended::Named(doc["needs_bytes"].as_u64().unwrap())
            }
            (Err(e), None) => Ended::Failed(format!("{e}; room {:?}", ledger.room_of())),
        };
        let seen = ledger.seen();
        Run { ended, seen }
    }

    fn as_it_is(&self, budget: u64, exact: bool) -> Run {
        self.run(budget, exact, &|_| ())
    }

    /// The budgets that the refusals name one after the other, to the one that the build completes
    /// in.
    fn named(&self) -> Vec<u64> {
        let mut named = vec![admitted_least(&self.input, self.host)];
        loop {
            let budget = *named.last().unwrap();
            match self.as_it_is(budget, false).ended {
                Ended::Named(needs) if needs > budget => named.push(needs),
                _ => return named,
            }
        }
    }
}

type Faults = BTreeSet<(usize, &'static str, Fault)>;

/// What is not as the tables say, changed by `wrong`; of a build that did not end, not that it held
/// less.
fn faults(run: &Run, wrong: &Wrong<'_>) -> Faults {
    let of = |seen: &Seen| {
        let mut table = (*seen.table).clone();
        wrong(&mut table);
        let pass = seen.pass;
        let faults = seen.faults(&table).into_iter();
        faults.map(move |(term, fault, ..)| (pass, term, fault))
    };
    let ended = matches!(run.ended, Ended::Done);
    let all = run.seen.iter().flat_map(of);
    all.filter(|f| ended || f.2 != Fault::Under).collect()
}

fn env(name: &str, or: u32) -> u32 {
    std::env::var(name).map_or(or, |n| n.parse().unwrap())
}

/// The first inputs of the property tests, of at most `LAB_ROWS` rows; every other one on the
/// threads that it says, the others on one.
fn cases(paged: &'static [bool]) -> impl Iterator<Item = Built> {
    let mut runner = proptest::test_runner::TestRunner::deterministic();
    let cases = (0..env("LAB_CASES", 60)).map(move |k| {
        let mut case = inputs().new_tree(&mut runner).unwrap().current();
        case.rows = case.rows.min(env("LAB_ROWS", 4_000).into());
        (k, case)
    });
    cases.flat_map(move |(k, case)| {
        paged.iter().map(move |&paged| {
            let (text, input) = case.input();
            let cores = if k % 2 == 0 { 1 } else { case.cores };
            Built {
                text,
                block: case.block,
                input,
                host: Host { cores, paged },
            }
        })
    })
}

fn row_name(table: &Table, k: usize) -> String {
    let row = table.rows[k];
    let how = match row.bytes.how {
        How::Exactly => "exactly",
        How::AtMost => "at most",
        How::Elastic => "elastic",
        How::Unreserved => "unreserved",
    };
    let (term, first) = (table.terms[row.term], table.passes[row.first]);
    format!("{term} from {first} ({how})")
}

/// What the passes of builds hold that their tables do not say, in the least budget, in exactly the
/// room of each pass and in ample budgets; the rows that no build met; and how near the bounds are.
#[test]
fn lab_1226_what_no_term_holds() {
    let mut found: BTreeMap<String, u32> = BTreeMap::new();
    let mut met = BTreeSet::new();
    let mut slack: BTreeMap<usize, Vec<f64>> = BTreeMap::new();
    let mut last = None;
    let mut builds = [0_u32; 4];
    let mut k_of = BTreeSet::new();
    for built in cases(&[false, true]) {
        let least = *built.named().last().unwrap();
        let runs = [
            ("the least", least, false),
            ("the room of each pass", least, true),
            ("twice the least", least * 2, false),
            ("1 GiB", 1 << 30, false),
        ];
        for (k, (name, budget, exact)) in runs.into_iter().enumerate() {
            let run = built.as_it_is(budget, exact);
            builds[k] += 1;
            match &run.ended {
                Ended::Done => {}
                Ended::Named(needs) => {
                    let seen = run.seen.last().unwrap();
                    println!(
                        "{name}: {:?} named {needs} in {budget}, passes {:?}, peaks {:?} of {:?} table {:?}",
                        built.host,
                        run.seen.iter().map(|s| s.pass).collect::<Vec<_>>(),
                        seen.peaks,
                        seen.of,
                        seen.table
                            .rows
                            .iter()
                            .filter(|r| r.lives(seen.pass))
                            .map(|r| (seen.table.terms[r.term], r.bytes.least))
                            .collect::<Vec<_>>()
                    );
                    *found.entry(format!("{name}: named")).or_default() += 1;
                }
                Ended::Failed(e) => {
                    if let Some(seen) = run.seen.last() {
                        println!(
                            "{name}: {e}: in {}, whole {}, passes {:?}: peaks {:?} of {:?}",
                            seen.table.passes[seen.pass],
                            seen.whole,
                            run.seen.iter().map(|s| s.pass).collect::<Vec<_>>(),
                            seen.peaks,
                            seen.table
                                .rows
                                .iter()
                                .filter(|r| r.lives(seen.pass))
                                .map(|r| (seen.table.terms[r.term], r.bytes.least, r.bytes.most))
                                .collect::<Vec<_>>()
                        );
                    }
                    let e = e.split(';').next().unwrap();
                    let e: String = e.chars().filter(|c| !c.is_ascii_digit()).collect();
                    *found.entry(format!("{name}: refused, {e}")).or_default() += 1;
                }
            }
            for (pass, term, fault) in faults(&run, &|_| ()) {
                let of = |s: &&Seen| s.pass == pass && s.table.terms.contains(&term);
                for seen in run.seen.iter().filter(of) {
                    let k = seen.table.terms.iter().position(|&t| t == term).unwrap();
                    let said = seen.faults(&seen.table);
                    if k_of.insert((pass, term, fault)) {
                        println!("{name}: {pass} {term} {said:?} {:?}", seen.of[k]);
                    }
                }
                let pass = run.seen[0].table.passes[pass];
                let what = format!("{name}: {pass}: {term} {fault:?}");
                *found.entry(what).or_default() += 1;
            }
            met.extend(run.seen.iter().flat_map(Seen::met));
            for seen in run.seen.iter().filter(|s| s.whole) {
                for (k, row) in seen.table.rows.iter().enumerate() {
                    let of = |r: &&Row| r.term == row.term && r.lives(seen.pass);
                    let one = seen.table.rows.iter().filter(of).count() == 1;
                    if row.lives(seen.pass) && one && matches!(run.ended, Ended::Done) {
                        let share = seen.peaks[row.term] as f64 / row.bytes.most.max(1) as f64;
                        slack.entry(k).or_default().push(share);
                    }
                }
            }
            last = run.seen.last().map(|seen| (*seen.table).clone());
        }
    }
    println!("builds: {builds:?}");
    let compared = everygraph_core::stage::COMPARED.each_ref();
    println!("plans compared: {:?}", compared.map(|n| n.load(Relaxed)));
    for (what, times) in found {
        println!("{times:5} {what}");
    }
    let table = last.unwrap();
    println!("never held: {:#?}", never(&table, &met));
    println!("| row | passes | held of the most: least | median | most |");
    for (k, mut of) in slack {
        of.sort_by(f64::total_cmp);
        let (name, n) = (row_name(&table, k), of.len());
        let [least, mid, most] = [of[0], of[n / 2], of[n - 1]];
        println!("| {name} | {n} | {least:.4} | {mid:.4} | {most:.4} |");
    }
}

/// `table` with the fault `how` in its row `k`, where it can have it.
fn with(table: &mut Table, k: usize, how: &str) -> bool {
    let row = &mut table.rows[k];
    let bytes = row.bytes.least;
    let less = |by: u64| match row.bytes.how {
        How::Elastic | How::Unreserved => (bytes - by, row.bytes.most),
        _ => (bytes - by, bytes - by),
    };
    match how {
        "left out" => {
            table.rows.remove(k);
        }
        "half of it" => (row.bytes.least, row.bytes.most) = less(bytes / 2),
        "a tenth less" => (row.bytes.least, row.bytes.most) = less(bytes.div_ceil(10)),
        "twice" => {
            row.bytes.least = 2 * bytes;
            row.bytes.most = row.bytes.most.saturating_mul(2);
        }
        _ => {
            let last = row.last.unwrap_or(table.passes.len() - 1);
            if last == row.first {
                return false;
            }
            row.last = Some(last - 1);
        }
    }
    true
}

/// A fault in each row of the tables: in how many builds the budget changes that the last plan
/// names, the ledger sees it, and a build with exactly the room of each pass is refused.
#[test]
fn lab_1226_who_sees_a_fault_in_a_row() {
    let mut rows: BTreeMap<(&str, usize), (String, [u32; 5])> = BTreeMap::new();
    let mut builds = 0;
    for built in cases(&[false]) {
        let least = *built.named().last().unwrap();
        let run = built.as_it_is(least, false);
        let much = built.as_it_is(1 << 30, false);
        let (as_it_is, as_much) = (faults(&run, &|_| ()), faults(&much, &|_| ()));
        let table = (*run.seen.last().unwrap().table).clone();
        let told = rooms(&run.seen);
        builds += 1;
        for k in 0..table.rows.len() {
            for how in [
                "left out",
                "half of it",
                "a tenth less",
                "twice",
                "to a pass sooner",
            ] {
                let mut wrong = table.clone();
                if table.rows[k].bytes.least == 0 || !with(&mut wrong, k, how) {
                    continue;
                }
                let wrong_in = |table: &mut Table| {
                    with(table, k, how);
                };
                let row = rows
                    .entry((how, k))
                    .or_insert_with(|| (row_name(&table, k), [0; 5]));
                let seen = faults(&run, &wrong_in) != as_it_is;
                let seen_much = faults(&much, &wrong_in) != as_much;
                let mut of_wrong = told.clone();
                for (_, table) in &mut of_wrong {
                    let mut table_of = (**table).clone();
                    wrong_in(&mut table_of);
                    *table = Arc::new(table_of);
                }
                let exact = built.run_in(least, Some(of_wrong), &wrong_in);
                let refused = matches!(exact.ended, Ended::Failed(_));
                let found = [
                    true,
                    wrong.least() != table.least(),
                    seen || seen_much,
                    refused,
                    seen || seen_much || refused,
                ];
                for (count, found) in row.1.iter_mut().zip(found) {
                    *count += u32::from(found);
                }
            }
        }
    }
    println!("{builds} inputs");
    let mut all = BTreeMap::<_, [u32; 5]>::new();
    for ((how, _), (name, counts)) in &rows {
        let kind = if name.ends_with("(unreserved)") {
            "unreserved"
        } else {
            "reserved"
        };
        let sums = all.entry((*how, kind)).or_default();
        for (sum, count) in sums.iter_mut().zip(counts) {
            *sum += count;
        }
    }
    for (what, sums) in all {
        println!("sum: {what:?} {sums:?}");
    }
    println!(
        "| fault | row | builds | the budget changes | the ledger sees it | refused in the room of \
         its pass | one of the two |"
    );
    for ((how, _), (name, [all, budget, seen, refused, one])) in rows {
        println!("| {how} | {name} | {all} | {budget} | {seen} | {refused} | {one} |");
    }
}

/// A fault in what the build does: in how many builds each check sees it.
#[test]
fn lab_1226_who_sees_a_fault_in_the_run() {
    let faults_of_the_run = [
        (
            32,
            "the pages left out of the plan, on a host that has them",
        ),
        (33, "the pages of the filled arrays left out of the plan"),
        (34, "the pages of the item counts left out of the plan"),
        (30, "the bitmap of a set already built counted as in `dev`"),
        (
            31,
            "the window and the buffer of a bitmap left out as in `dev`",
        ),
        (20, "64 KiB more in the memory of the list buffers"),
        (21, "the tallies never given back"),
        (22, "half of the bucket directory reserved"),
        (23, "the bucket directory held twice for a moment"),
        (24, "the pass of the lists not said"),
        (
            25,
            "the function of the tallies gives half, in the plan and in the run",
        ),
        (26, "4 KiB more for the counts, on two threads or more"),
        (27, "4 KiB more for the counts, above 10,000 items"),
        (28, "a unit of the dictionary takes twice its bytes"),
        (29, "1 MiB more in the memory of the dictionary"),
    ];
    println!(
        "| fault | builds | refused at the least | the ledger sees it | one of the two or refused in the room of its pass |"
    );
    let paged = match env("LAB_PAGED", 0) {
        0 => &[false],
        _ => &[true],
    };
    let built: Vec<_> = cases(paged).collect();
    let least: Vec<_> = built.iter().map(|b| *b.named().last().unwrap()).collect();
    let clean = |b: &Built, budget| faults(&b.as_it_is(budget, false), &|_| ());
    for (k, name) in faults_of_the_run {
        if ![0, u32::from(k)].contains(&env("LAB_FAULT", 0)) {
            continue;
        }
        let mut row = [0_u32; 4];
        for (built, &least) in built.iter().zip(&least) {
            let before = [least, 1 << 30].map(|budget| clean(built, budget));
            FAULT.store(k, Relaxed);
            let run = built.as_it_is(least, false);
            let much = built.as_it_is(1 << 30, false);
            let exact = built.as_it_is(least, true);
            FAULT.store(0, Relaxed);
            let refused = !matches!(run.ended, Ended::Done);
            let seen = faults(&run, &|_| ())
                .difference(&before[0])
                .next()
                .is_some()
                || faults(&much, &|_| ())
                    .difference(&before[1])
                    .next()
                    .is_some();
            let found = seen || refused || !matches!(exact.ended, Ended::Done);
            for (count, found) in row.iter_mut().zip([true, refused, seen, found]) {
                *count += u32::from(found);
            }
        }
        let [all, refused, seen, found] = row;
        println!("| {name} | {all} | {refused} | {seen} | {found} |");
    }
}

/// Inputs whose rows give the types: how often one is refused before its last budget, today and if
/// the first checkpoint knew what the read of each type finds.
#[test]
fn lab_1226_one_refusal_for_all_types() {
    println!("| rows | types | how | refusals | first | last |");
    // With `LAB_LINES` and `LAB_NODES` one larger table of 23 types, read in blocks of 1 MiB.
    let large = env("LAB_LINES", 0) > 0;
    let one = [(env("LAB_LINES", 0).into(), env("LAB_NODES", 0).into())];
    let small = [(2_000, 20_000), (40_000, 4_000), (100_000, 50_000_u64)];
    for &(rows, nodes) in if large { &one[..] } else { &small[..] } {
        for types in [2, 5, 23, 64_u64] {
            if large && types != 23 || !large && rows * types * types > 200_000_000_u64 {
                continue;
            }
            let case = Case {
                rows,
                nodes,
                block: if large { 1 << 20 } else { 1 << 16 },
                directed: true,
                in_adjacency: true,
                names: Names::TypesOfRows(types),
                shape: InputShape::PLAIN,
                cores: 1,
            };
            let (text, input) = case.input();
            let (block, host) = (case.block, Host::from(1));
            let built = Built {
                text,
                block,
                input,
                host,
            };
            let mut last = Vec::new();
            let ways = [("as it is", 41), ("all known", 42), ("all counted", 0)];
            for (how, then) in &ways[..env("LAB_WAYS", 3) as usize] {
                let named = built.named();
                let budget = *named.last().unwrap();
                // With the bytes of `dev` a build can end in the middle at its last budget.
                let ends = match built.as_it_is(budget, false).ended {
                    Ended::Done => "",
                    _ => ", **fails**",
                };
                println!(
                    "| {rows} | {types} | {how} | {} | {} | {budget}{ends} |",
                    named.len() - 1,
                    named[0]
                );
                last.push(budget);
                FAULT.store(40, Relaxed);
                built.as_it_is(1 << 30, false);
                FAULT.store(*then, Relaxed);
            }
            FAULT.store(0, Relaxed);
        }
    }
}

/// A graph of the corpus, the text file that `LAB_GRAPH` names: what each pass holds at the most
/// beside what the last plan says, and the rows that say more than 1 MB above what is held.
#[test]
fn lab_1226_a_graph() {
    use everygraph_ingest::build::{BuildOptions, GraphOptions};
    let Ok(path) = std::env::var("LAB_GRAPH") else {
        return;
    };
    let text = std::fs::read(path).unwrap();
    let block = 1 << 20;
    let options = BuildOptions::new(GraphOptions::default(), threads(1));
    let input = input_of(&text, block, options);
    let built = Built {
        text,
        block,
        input,
        host: Host {
            cores: 1,
            paged: true,
        },
    };
    let budget = u64::from(env("LAB_MB", 4_000)) * 1_000_000;
    let run = built.as_it_is(budget, false);
    println!("in {budget}: done {}", matches!(run.ended, Ended::Done));
    println!("faults: {:?}", faults(&run, &|_| ()));
    println!("| pass | held | the plan, at the least |");
    for seen in &run.seen {
        let held: u64 = seen.peaks.iter().sum();
        let said = seen.table.held(seen.pass);
        println!("| {} | {held} | {said} |", seen.table.passes[seen.pass]);
        for (term, name) in seen.table.terms.iter().enumerate() {
            let rows = seen.table.rows.iter();
            let rows = rows.filter(|row| row.term == term && row.lives(seen.pass));
            let said: u64 = rows.map(|row| row.bytes.least).sum();
            let held = seen.peaks[term];
            if said.abs_diff(held) > 1_000_000 {
                println!("|   {name} | {held} | {said} |");
            }
        }
    }
}

/// PROTOTYPE: 40,000 rows with `LAB_TYPES` types in `LAB_BYTES` bytes: each pass, what it holds and
/// what the plan of the identifiers says of it.
#[test]
fn lab_1226_debug_types() {
    let case = Case {
        rows: env("LAB_LINES", 40_000).into(),
        nodes: env("LAB_NODES", 4_000).into(),
        block: env("LAB_BLOCK", 1 << 16) as usize,
        directed: true,
        in_adjacency: true,
        names: Names::TypesOfRows(env("LAB_TYPES", 23).into()),
        shape: InputShape::PLAIN,
        cores: 1,
    };
    let (text, input) = case.input();
    let (block, host) = (case.block, Host::from(1));
    let built = Built {
        text,
        block,
        input,
        host,
    };
    let named = built.named();
    println!("named {named:?}");
    // With 0, the last budget that a refusal names.
    let budget = match env("LAB_BYTES", 0) {
        0 => *named.last().unwrap(),
        bytes => bytes.into(),
    };
    let run = built.as_it_is(budget, false);
    if let Ended::Failed(e) = &run.ended {
        println!("failed {e}");
    }
    println!("done {}", matches!(run.ended, Ended::Done));
    let mut before = None;
    for seen in &run.seen {
        let table = &seen.table;
        let sum = |table: &Table| {
            (0..table.passes.len())
                .map(|p| table.held(p))
                .collect::<Vec<_>>()
        };
        if before.as_ref() != Some(&sum(table)) {
            println!("plan: least {} of {:?}", table.least(), sum(table));
            before = Some(sum(table));
        }
        println!(
            "  {}: held {}",
            table.passes[seen.pass],
            seen.peaks.iter().sum::<u64>()
        );
        for row in table.rows.iter().filter(|r| r.lives(seen.pass)) {
            let (held, said) = (seen.peaks[row.term], row.bytes);
            if held != said.least {
                println!(
                    "    {} held {held}, {:?} {}",
                    table.terms[row.term], said.how, said.least
                );
            }
        }
    }
}
