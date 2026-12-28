// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What a plan and its run say of memory that is not known, or not there: a run that learns
//! what it needs on the way (`docs/ux-contract.md` P-22), and one whose graph file does not
//! fit beside it (§ 6.2). The figures of each text are read from the plan, whose arithmetic
//! has its own tests in the engine.

use std::num::NonZeroUsize;

use everygraph_engine::planner::{self, Band, GraphFacts, Machine, Plan, Request};
use everygraph_engine::run::Call;
use everygraph_host::explain::explain;
use everygraph_host::message::{self, AtCounts, PythonCall, Refused, Warning};
use everygraph_host::render::{Event, Surface, render};
use everygraph_host::text::{Style, size, typed};
use everygraph_kernels::operation::{Holds, Value as Arg};
use serde_json::Value;

use super::explain::declared::counting::{DEALING, GATHERING, KEPT, SPLITTING};
use super::explain::{GB, MB, call, file, machine, orkut, plan_of, refusal, text, ways, words};

/// The least budget at which the plan of `call` on `graph` is as `is` says.
fn least(call: &Call, graph: &GraphFacts, is: impl Fn(&Plan) -> bool) -> u64 {
    let (mut refused, mut runs) = (0, 60 * GB);
    while runs - refused > 1 {
        let middle = refused.midpoint(runs);
        if is(&plan_of(call, graph, None, Some(middle))) {
            runs = middle;
        } else {
            refused = middle;
        }
    }
    runs
}

/// The warnings of a run of `was` that counted `holds` for the holder `name`, and the plan
/// that it goes on with.
fn counted(was: &Plan, name: &'static str, holds: Holds) -> (Plan, Vec<Warning>) {
    let now = was.counted(&[(name, holds)]);
    let said = if now.fits() {
        AtCounts::of(was).say(was, &now)
    } else {
        Vec::new()
    };
    (now, said)
}

/// `warning` as the command line prints it.
fn printed(warning: &Warning) -> String {
    render(
        &[Event::Warning(warning)],
        Surface::Command,
        Style::PLAIN,
        80,
    )
}

/// `bytes`, some megabytes, as a size that is no less.
fn above(bytes: u64) -> String {
    size(bytes.next_multiple_of(if bytes < 100 * MB { MB / 10 } else { MB }))
}

/// `text` with every run of spaces and line breaks as one space.
fn flat(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A refusal before any work of an operation that counts what it needs says both figures, at
/// least this and enough for sure, and calls neither the smallest budget that works: no run
/// knows it yet. Each figure is true on both of its sides, by the planner: the first is the
/// least budget that is admitted, and the second the least in which the run ends also when it
/// counts the most that its entry allows.
#[test]
fn a_refusal_before_the_first_count_says_both_figures() {
    let op = call("communities");
    let graph = orkut();
    let at_least = least(&op, &graph, Plan::fits);
    let most = plan_of(&op, &graph, None, Some(60 * GB));
    let stage = most.stages().iter().find(|s| s.name == "communities");
    let holders = &stage.unwrap().holders;
    let quotients = holders
        .iter()
        .find(|h| h.name == "quotient graphs")
        .unwrap();
    let most = Holds::exactly(quotients.most.unwrap());
    let enough = least(&op, &graph, |p| {
        p.fits() && counted(p, quotients.name, most).0.fits()
    });
    assert!(at_least * 3 < enough, "{at_least} {enough}");

    let refused = plan_of(&op, &graph, None, Some(200 * MB));
    let doc = refusal(&refused);
    assert_eq!(doc["message"], "Not enough memory for this step.");
    let why = words(&doc, "why");
    let (needs, rest) = why.split_once(": ").unwrap();
    assert_eq!(
        needs,
        format!(
            "communities needs at least {} on 16 threads to count its first quotient graph",
            size(refused.counting_bytes())
        )
    );
    let (_, after) = rest.split_once(". ").unwrap();
    assert_eq!(
        after,
        format!(
            "Once it is counted, it needs at most {}. The budget is 200 MB. The edges stay on \
             disk either way.",
            size(refused.peak_bytes())
        )
    );
    assert_eq!(doc["smallest_budget_bytes"], Value::Null);
    let memory = |bytes| format!("--memory {}", typed(bytes));
    assert_eq!(
        ways(&doc),
        [
            (memory(enough), "enough for sure".to_owned()),
            (
                memory(at_least),
                "at least this; it may be refused again once it has counted".to_owned()
            ),
        ]
    );
    let needed: Vec<&Value> = doc["ways_forward"].as_array().unwrap().iter().collect();
    assert_eq!(needed[0]["needs_bytes"], enough);
    assert_eq!(needed[1]["needs_bytes"], at_least);
    // `explain` and the exception in Python say the same.
    let fits = format!(
        "\n  fits     no — needs at least {}, the budget is 200 MB\n",
        size(refused.counting_bytes())
    );
    assert!(text(&refused, Surface::Command).contains(&fits));
    let python = message::refused(
        Surface::Python,
        &Refused {
            document: &doc,
            held_elsewhere: None,
            operation: "communities",
            graph: "com-orkut.eg",
        },
    );
    assert!(python.headline.starts_with(&format!(
        "communities() needs at least {}",
        size(refused.counting_bytes())
    )));
    assert!(python.why[0].starts_with("Once it is counted, it needs at most "));
}

/// An operation whose holder has no bound names no second figure: nothing is enough for sure.
#[test]
fn a_run_of_no_bound_says_only_what_it_needs_at_least() {
    let op = GATHERING.call([]).unwrap();
    let doc = refusal(&plan_of(&op, &orkut(), None, Some(60 * MB)));
    assert_eq!(doc["smallest_budget_bytes"], Value::Null);
    let ways = ways(&doc);
    let [(_, note)] = ways.as_slice() else {
        panic!("{ways:?}")
    };
    assert!(note.starts_with("the least it needs; "), "{note}");
}

/// A plan of a run that counts in two steps says both, and what it can come to.
#[test]
fn a_plan_says_that_its_run_is_decided_twice() {
    let op = call("communities");
    let p = plan_of(&op, &orkut(), None, Some(4 * GB));
    assert_eq!(p.band(), Band::Checkpoint);
    let fits = text(&p, Surface::Command);
    let (fits, _) = fits.split_once("\n  plan ").unwrap();
    let (_, fits) = fits.split_once("  fits     ").unwrap();
    assert_eq!(
        flat(fits),
        format!(
            "{} of 4.0 GB budget (--memory) to count the first quotient graph, then up to {}: \
             decided once it is counted, and again at the second",
            size(p.counting_bytes()),
            size(p.peak_bytes())
        )
    );
    assert!(fits.lines().all(|l| l.chars().count() <= 80), "{fits}");
    let doc = everygraph_host::document::plan(&p);
    assert_eq!(doc["checkpoint"]["counts"], "the first quotient graph");
    assert_eq!(doc["checkpoint"]["then"], "the second");
    // A later iteration makes a new quotient graph each time.
    let more = op.with("iterations", Arg::Count(3)).unwrap();
    let doc = everygraph_host::document::plan(&plan_of(&more, &orkut(), None, Some(4 * GB)));
    assert_eq!(doc["checkpoint"]["then"], "the next ones");
}

/// At the first of two counts the run is refused only when what it counted does not fit. Its
/// refusal has both ways, the sure one first. When that fits and the sure budget does not, it
/// goes on, and says so at once: with the way that is enough, or, where that is more than the
/// machine has, without one. When both fit, it says nothing.
#[test]
fn at_the_first_count_a_run_goes_on_or_says_why_not() {
    let op = SPLITTING.call([]).unwrap();
    let graph = orkut();
    let was = plan_of(&op, &graph, None, Some(1_100 * MB));
    assert_eq!(was.band(), Band::Checkpoint);
    let holds = |least, most| Holds { least, most };
    let (refused, _) = counted(&was, KEPT, holds(1_200 * MB, 1_500 * MB));
    let doc = refusal(&refused);
    let [x, y] = [refused.counting_bytes(), refused.peak_bytes()];
    assert_eq!(doc["message"], "Not enough memory to go on.");
    assert_eq!(doc["when"], "checkpoint");
    assert_eq!(doc["cause"]["named"], "first_count");
    assert_eq!(doc["smallest_budget_bytes"], Value::Null);
    assert_eq!(
        words(&doc, "why"),
        format!(
            "splitting needs at least {}, now its first half of the kept lists is counted. The \
             size of the other half is known only late in the run. The budget is 1.1 GB.",
            size(x)
        )
    );
    let memory = |bytes| format!("--memory {}", typed(bytes));
    assert_eq!(
        ways(&doc),
        [
            (
                memory(y),
                "enough, whatever the size of the other half".to_owned()
            ),
            (
                memory(x),
                "at least this; it may be refused again at the other half".to_owned()
            ),
        ]
    );

    let (now, said) = counted(&was, KEPT, holds(700 * MB, 1_000 * MB));
    assert!(now.goes_on() && now.open());
    let [open] = said.as_slice() else {
        panic!("{said:?}")
    };
    let (x, y) = (size(now.counting_bytes()), size(now.peak_bytes()));
    assert_eq!(open.code, "memory-open");
    let enough = typed(now.peak_bytes());
    let shown = printed(open);
    assert_eq!(
        flat(&shown),
        format!(
            "! splitting may need more than its budget, late in the run. It needs at least {x}, \
             now its first half of the kept lists is counted, and at most {y}, by the size of \
             the other half. The budget is 1.1 GB. To be sure: --memory {enough} enough, \
             whatever the size of the other half The run goes on. Ctrl-C stops it safely."
        )
    );
    assert!(shown.contains(&format!("\n\n  To be sure:\n    --memory {enough} ")));
    // In Python the warning has the same words, on one line.
    let python = render(&[Event::Warning(open)], Surface::Python, Style::PLAIN, 80);
    assert_eq!(
        python,
        format!(
            "splitting may need more than its budget, late in the run. {} To be sure: \
             memory=\"{enough}\" (enough, whatever the size of the other half). The run goes on. \
             Ctrl-C stops it safely.\n",
            open.why
        )
    );
    let doc = open.document();
    assert_eq!(doc["ways_forward"][0]["command"], memory(now.peak_bytes()));

    // A machine that has less than the most.
    let small = planner::plan(&op, &graph, &machine(Some(1_100 * MB)), &given(1_100 * MB));
    let (_, said) = counted(&small.unwrap(), KEPT, holds(700 * MB, 1_000 * MB));
    assert!(said[0].ways.is_empty());
    assert!(said[0].why.ends_with(&format!(
        "The budget is 1.1 GB, and {y} are more than this machine has."
    )));

    let (now, said) = counted(&was, KEPT, Holds::exactly(700 * MB));
    assert!(now.goes_on() && !now.open());
    assert_eq!(said, []);

    // A refusal calls enough what is so on the fewest threads. A run in it is told nothing,
    // though its own threads may not get it: the second count then begins it again on fewer. In
    // less it is told the same figure as the refusal, not what is enough on all its threads.
    let op = DEALING.call([]).unwrap();
    let low = plan_of(&op, &graph, None, Some(least(&op, &graph, Plan::fits)));
    let (refused, _) = counted(&low, KEPT, holds(200 * MB, 400 * MB));
    assert!(!refused.fits());
    let enough = refused.peak_bytes();
    for (budget, sure) in [(enough, true), (enough - 1, false)] {
        let was = plan_of(&op, &graph, None, Some(budget));
        let (now, said) = counted(&was, KEPT, holds(200 * MB, 400 * MB));
        assert!(now.goes_on() && now.peak_bytes() > budget, "{budget}");
        assert!(size(now.peak_bytes()) != size(enough));
        let told = [(
            memory(enough),
            "enough, whatever the size of the other half",
        )];
        let warned: Vec<_> = (said.iter().flat_map(|w| &w.ways))
            .map(|way| (way.command.clone(), &*way.note))
            .collect();
        assert_eq!(
            warned,
            told[usize::from(sure)..],
            "{budget} beside {enough}"
        );
    }
}

fn given(memory: u64) -> Request {
    Request {
        memory: Some((memory, planner::Origin::Argument)),
        ..Request::default()
    }
}

/// A run whose count does not fit on its threads and fits on fewer says that it begins again,
/// with both numbers.
#[test]
fn a_run_that_begins_again_says_its_threads() {
    use super::explain::declared::counting::TALLYING;
    let op = TALLYING.call([]).unwrap();
    let was = plan_of(&op, &orkut(), None, Some(1_100 * MB));
    assert_eq!((was.band(), was.threads().get()), (Band::Checkpoint, 16));
    let (now, said) = counted(&was, KEPT, Holds::exactly(700 * MB));
    assert!(now.begins_again());
    let threads = match now.threads().get() {
        1 => "1 thread".to_owned(),
        n => format!("{n} threads"),
    };
    assert_eq!(said[0].code, "begins-again");
    assert_eq!(
        said[0].message,
        format!(
            "tallying begins again on {threads}: what it counted does not fit its budget on 16."
        )
    );
}

/// A run that begins again counts again what it counted, and says once that its budget may not
/// be enough, and that it reads its file again. Here it begins again at its second count, on
/// one thread, in a budget that holds what it counts and not the most that its first count
/// leaves open; and the memory free holds its file only beside what it held before that count.
/// Kills a warning of each count, and one that is never said.
#[test]
fn a_run_that_begins_again_says_each_warning_once() {
    let op = DEALING.call([]).unwrap();
    let graph = file("web.eg", (3_000_000, 200_000_000, 1_000), 2 * GB, false);
    // More apart than what 16 threads hold of their own, so that the first count goes on.
    let first = Holds {
        least: 300 * MB,
        most: 1_200 * MB,
    };
    let second = Holds::exactly(900 * MB);
    let planned = |threads, memory, free| {
        let force = planner::Force {
            threads: NonZeroUsize::new(threads),
            regime: Some(planner::Regime::Mapped),
            ..planner::Force::default()
        };
        let request = Request {
            force,
            ..given(memory)
        };
        planner::plan(&op, &graph, &left(free), &request).unwrap()
    };
    let alone = planned(1, 60 * GB, 60 * GB).counted(&[(KEPT, second)]);
    let budget = alone.peak_bytes();
    let until = planned(0, budget, 60 * GB).counting_bytes();
    let was = planned(0, budget, until + graph.data_bytes);
    assert_eq!((was.band(), was.threads().get()), (Band::Checkpoint, 16));
    assert_eq!(was.read_again(), None);

    let at_counts = AtCounts::of(&was);
    let (mut run, mut follows) = (was.clone(), was);
    let (mut said, mut again) = (Vec::new(), Vec::new());
    for holds in [first, second, first, second] {
        let now = run.counted(&[(KEPT, holds)]);
        assert!(now.fits());
        again.push(now.read_again().is_some());
        let warnings = at_counts.say(&follows, &now);
        said.push(warnings.iter().map(|w| w.code).collect::<Vec<_>>());
        if now.begins_again() {
            run = now.clone();
        }
        follows = now;
    }
    assert_eq!(follows.threads().get(), 1);
    assert!(again[0] && again[1] && again[3], "{again:?}");
    let open = &["memory-open", "read-again"][..];
    assert_eq!(said, [open, &["begins-again"], &[], &[]]);
}

/// What the fast mode of `communities` counts changes from run to run, so no refusal of it says
/// a figure as exact or as the smallest budget: at each count it says what this run needed, and
/// what is enough for any, which is what its plan said before any count. A run that goes on in
/// less than that, or begins again in less, says so too, also once nothing is left to count.
/// Kills a refusal that takes the counts of one run for those of the next.
#[test]
fn a_call_whose_counts_change_says_what_is_enough_for_any_run() {
    let op = call("communities").with("deterministic", Arg::Bool(false));
    let (op, graph) = (op.unwrap(), orkut());
    let before = refusal(&plan_of(&op, &graph, None, Some(200 * MB)));
    let enough = before["ways_forward"][0]["needs_bytes"].as_u64().unwrap();
    let was = plan_of(&op, &graph, None, Some(1_100 * MB));
    assert_eq!(was.band(), Band::Checkpoint);
    let quotients = "quotient graphs";
    let open = Holds {
        least: 1_200 * MB,
        most: 1_500 * MB,
    };
    for (holds, now) in [
        (
            open,
            " at least {} in this run, now its first quotient graph is counted",
        ),
        (Holds::exactly(1_200 * MB), " {} in this run"),
    ] {
        let (refused, _) = counted(&was, quotients, holds);
        let doc = refusal(&refused);
        let needs = refused.counting_bytes();
        assert_eq!(doc["cause"]["named"], "this_run");
        assert_eq!(doc["smallest_budget_bytes"], Value::Null);
        assert_eq!(
            words(&doc, "why"),
            format!(
                "communities needs{}. What it counts changes from run to run, and {} is enough \
                 for any. The budget is 1.1 GB.",
                now.replace("{}", &size(needs)),
                size(enough)
            )
        );
        let memory = |bytes| format!("--memory {}", typed(bytes));
        let again = "at least this; it may be refused again once it has counted";
        let both = [
            (memory(enough), "enough for sure".to_owned()),
            (memory(needs), again.to_owned()),
        ];
        assert_eq!(ways(&doc), both);
    }

    let less = Holds {
        least: 500 * MB,
        ..open
    };
    let (now, said) = counted(&was, quotients, less);
    assert!(now.goes_on() && now.open());
    let sure = typed(enough);
    assert_eq!(
        flat(&printed(&said[0])),
        format!(
            "! communities may need more than its budget, late in the run. What it counts \
             changes from run to run, and {} is enough for any. The budget is 1.1 GB. To be \
             sure: --memory {sure} enough for sure The run goes on. Ctrl-C stops it safely.",
            size(enough)
        )
    );
    // The run on fewer threads counts anew, and may count more.
    let needs = now.counting_bytes();
    let was = plan_of(&op, &graph, None, Some(needs - 1));
    let (now, said) = counted(&was, quotients, Holds::exactly(500 * MB));
    assert!(now.begins_again() && !now.open());
    let codes: Vec<_> = said.iter().map(|w| w.code).collect();
    assert_eq!(codes, ["begins-again", "memory-open"]);
    let (now, said) = counted(&was, quotients, Holds::exactly(300 * MB));
    assert!(now.goes_on());
    assert_eq!(said, []);
}

/// forest-26 of `docs/FINDINGS.md`: 67,108,864 nodes, edges 644 MB, undirected.
fn forest() -> GraphFacts {
    file(
        "forest-26.eg",
        (67_108_864, 134_217_726, 30),
        644_245_094,
        false,
    )
}

/// A machine of 61 GB whose limit leaves a run `free` bytes.
fn left(free: u64) -> Machine {
    machine(Some(free))
}

/// The plan of `op` on `graph` with the budget `memory`, where a limit leaves it `free`.
fn within(op: &Call, graph: &GraphFacts, memory: u64, free: u64) -> Plan {
    let request = Request {
        threads: Some((NonZeroUsize::new(16).unwrap(), planner::Origin::Argument)),
        ..given(memory)
    };
    planner::plan(op, graph, &left(free), &request).unwrap()
}

/// A run on the map whose edges do not fit in the memory free beside it says that it reads
/// its file again, before the work: what it holds, the edges, what is free for them, and how
/// much more keeps them. With that much more free it says nothing.
/// The warning follows the memory and never the budget, and names none: at the least budget
/// of the same run, on a machine with free memory, nothing is said.
#[test]
fn a_run_whose_file_does_not_fit_beside_it_says_so() {
    let op = call("kcore");
    let budget = plan_of(&op, &forest(), None, None).peak_bytes() + 130 * MB;
    let p = within(&op, &forest(), budget, budget);
    let again = p.read_again().expect("a file that is read again");
    assert_eq!(again.holds, p.peak_bytes());
    assert_eq!(again.edges, 644_245_094);
    assert_eq!(again.free, 130 * MB);
    assert_eq!(again.missing, again.edges - again.free);
    let doc = everygraph_host::document::plan(&p);
    let errors = everygraph_fixtures::schema::errors("plan:1", &doc);
    assert!(errors.is_empty(), "{errors:?}\n{doc}");
    let warnings = message::of_plan(&doc);
    let [warning] = warnings.as_slice() else {
        panic!("{warnings:?}")
    };
    assert_eq!(
        printed(warning),
        format!(
            "\
! forest-26.eg does not fit in memory beside this run: it is read many times.

  The run holds {}, the edges take 644 MB, and {} are free for them.

  Faster:
    with {} more free on the machine, or in the container's limit

  The run goes on. Ctrl-C stops it safely.
",
            size(again.holds),
            size(again.free),
            above(again.missing)
        )
    );
    assert!(!warning.message.contains("budget") && !warning.why.contains("budget"));
    let note = format!(
        "forest-26.eg does not fit in memory beside this run: it is read many times; with {} \
         more free, once",
        above(again.missing)
    );
    assert_eq!(doc["regime"]["read_again"]["reason"], note);
    let shown = explain(&doc, Surface::Command, true, None);
    let (_, said) = shown.split_once("\n  note     ").unwrap();
    assert!(flat(said).starts_with(&note), "{shown}");
    // Its line says how much was read while it runs (P-3), and one pass is less than `B_PLAN`.
    assert!(again.edges < everygraph_host::render::B_PLAN && everygraph_host::render::long(&doc));

    // A limit that the run fills.
    let full = everygraph_host::document::plan(&within(&op, &forest(), again.holds, again.holds));
    assert!(
        message::of_plan(&full)[0]
            .why
            .ends_with(" and nothing is free for them.")
    );

    let half = budget + again.missing / 2;
    let p = within(&op, &forest(), budget, half);
    let left = p.read_again().expect("the other half is missing");
    assert_eq!(left.missing, again.missing - again.missing / 2);
    let free = budget + again.missing;
    for free in [free, 40 * GB] {
        let p = within(&op, &forest(), budget, free);
        assert_eq!(p.read_again(), None);
        let doc = everygraph_host::document::plan(&p);
        assert_eq!(message::of_plan(&doc), []);
        assert!(doc["regime"].get("read_again").is_none() && !everygraph_host::render::long(&doc));
        assert!(!explain(&doc, Surface::Command, true, None).contains("  note "));
    }
}

/// Where the number of passes is known, or its bound, the warning says it with the bytes.
/// A run that reads its file once has nothing to say, whatever is free; nor has a stream,
/// whose plan says its passes. Both are of what the run reads of its file: not of lists that it
/// never reads, nor of those that it built in memory. Kills a figure of both directions for a
/// run along one, and passes over merged lists that are told as passes over the file.
#[test]
fn the_passes_are_said_where_they_are_known() {
    let ranks = |max_iter, tol| {
        let op = everygraph_engine::call(
            "pagerank",
            [("max_iter", Arg::Count(max_iter)), ("tol", Arg::Real(tol))],
        );
        op.unwrap()
    };
    let mut graph = file("web.eg", (4_000_000, 60_000_000, 1_000), 200 * MB, true);
    graph.inn = Some(planner::InLists {
        data_bytes: 200 * MB,
        max_degree: 1_000,
    });
    let said = |op: &Call, free| {
        let p = within(op, &graph, free, free);
        let doc = everygraph_host::document::plan(&p);
        (p.regime(), message::of_plan(&doc), doc)
    };
    let (_, warnings, doc) = said(&ranks(12, 0.0), 350 * MB);
    assert_eq!(
        warnings[0].message,
        "web.eg does not fit in memory beside this run: it is read 12 times."
    );
    assert!(
        warnings[0]
            .why
            .ends_with(" are free for them: 12 passes read 2.4 GB."),
        "{}",
        warnings[0].why
    );
    let reason = words(&doc["regime"]["read_again"], "reason");
    assert!(
        reason.contains("it is read 12 times, 2.4 GB; with "),
        "{reason}"
    );
    let (_, warnings, doc) = said(&ranks(100, 1e-6), 350 * MB);
    assert_eq!(
        warnings[0].message,
        "web.eg does not fit in memory beside this run: it is read up to 100 times."
    );
    assert!(warnings[0].why.ends_with(": up to 100 passes read 20 GB."));
    let reason = words(&doc["regime"]["read_again"], "reason");
    assert!(
        reason.contains("up to 100 times, 20 GB at most; with "),
        "{reason}"
    );
    assert_eq!(said(&ranks(1, 0.0), 350 * MB).1, []);
    assert_eq!(said(&ranks(12, 0.0), 40 * GB).1, []);
    // It pulls along the in-lists, 200 MB, and never reads the out-lists, as large: that is
    // the room it needs.
    let again = |p: &Plan| p.read_again().map(|a| (a.edges, a.passes));
    let pulls = within(&ranks(12, 0.0), &graph, 350 * MB, 350 * MB);
    let twelve = planner::Passes {
        low: 12,
        high: 12,
        bytes: 12 * 200 * MB,
    };
    assert_eq!(again(&pulls), Some((200 * MB, Some(twelve))));
    let missing = pulls.read_again().unwrap().missing;
    let enough = within(&ranks(12, 0.0), &graph, 350 * MB, 350 * MB + missing);
    assert_eq!(
        (enough.regime(), again(&enough)),
        (planner::Regime::Mapped, None)
    );
    // The passes over lists that a run built in memory read no file: only those of their
    // build do. The merge of both directions reads each twice; so does the turn of the
    // out-lists where the file has no in-lists.
    let twice = |edges| planner::Passes {
        low: 2,
        high: 2,
        bytes: 2 * edges,
    };
    let merged = within(&call("communities"), &graph, GB, GB);
    assert_eq!(again(&merged), Some((400 * MB, Some(twice(400 * MB)))));
    graph.inn = None;
    let holds = within(&ranks(12, 0.0), &graph, 2 * GB, 2 * GB).peak_bytes();
    let half = holds + 100 * MB;
    let turned = within(&ranks(12, 0.0), &graph, half, half);
    assert_eq!(again(&turned), Some((200 * MB, Some(twice(200 * MB)))));
    let streamed = within(&call("pagerank"), &orkut(), 300 * MB, 300 * MB);
    assert_eq!(streamed.regime(), planner::Regime::Streamed);
    assert_eq!(streamed.read_again(), None);
}

/// A run that comes to hold so much at its count that its file no longer fits beside it says
/// it there, once: not when its plan said it before.
#[test]
fn a_run_says_at_its_count_that_it_reads_its_file_again_from_there() {
    let op = call("communities");
    let least = plan_of(&op, &orkut(), None, Some(2 * GB)).counting_bytes();
    let at = |free| planner::plan(&op, &orkut(), &left(free), &given(free)).unwrap();
    let codes = |was: &Plan| -> Vec<&str> {
        let quotients = Holds::exactly(300 * MB);
        let (now, said) = counted(was, "quotient graphs", quotients);
        assert!(now.goes_on());
        said.iter().map(|w| w.code).collect()
    };
    let was = at(least + 600 * MB);
    assert_eq!(was.read_again(), None);
    assert_eq!(codes(&was), ["read-again"]);
    let was = at(least + 400 * MB);
    assert!(was.read_again().is_some());
    assert_eq!(codes(&was), [""; 0]);
    // It fits beside the run also then.
    assert_eq!(codes(&at(least + 900 * MB)), [""; 0]);
}

/// The ways of a refusal in Python are calls that give the budget.
#[test]
fn both_ways_are_calls_in_python() {
    let op = call("communities");
    let p = plan_of(&op, &orkut(), None, Some(200 * MB));
    let doc = message::refused_document(p.refusal().unwrap(), PythonCall::Call(&op));
    for way in doc["ways_forward"].as_array().unwrap() {
        let budget = words(way, "command").strip_prefix("--memory ").unwrap();
        assert_eq!(way["python"], format!("g.communities(memory=\"{budget}\")"));
    }
}
