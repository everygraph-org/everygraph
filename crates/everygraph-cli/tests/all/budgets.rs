// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A budget that a refusal names completes what was refused (`docs/ux-contract.md` P-13 to
//! P-15, P-22): every command, every operation of the registry, each kind of output, on an
//! undirected and a directed graph. The commands come from `--help` and the operations from
//! `--json-usage`, so a new one is in the table by its declaration.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Output;

use serde_json::Value;

use crate::support::{self, dir, document, run, run_with, schema, stderr, stdout};

/// A command of the table: its words but the budget, typed in a directory of its own.
struct Case {
    dir: PathBuf,
    args: Vec<String>,
    /// `EVERYGRAPH_MEMORY` alone sets the budget of a command without `--memory`.
    variable: bool,
    /// The files that each try finds as they were made, each a copy of the other.
    fresh: Vec<(PathBuf, PathBuf)>,
}

/// A budget that a refusal names: the words to type, its bytes, and whether its note says that
/// the command may be refused again there.
#[derive(Clone, Debug)]
struct Named {
    words: Vec<String>,
    bytes: u64,
    may_need_more: bool,
}

impl Case {
    fn at(&self, budget: &[String], more: &[&str]) -> Output {
        for (from, to) in &self.fresh {
            let _ = std::fs::remove_file(to);
            std::fs::copy(from, to).unwrap();
        }
        let mut args: Vec<&str> = self.args.iter().map(String::as_str).collect();
        args.extend(more);
        if self.variable {
            let [memory, bytes] = budget else {
                panic!("{budget:?} for {self}")
            };
            assert_eq!(memory, "--memory");
            return run_with(&self.dir, &args, &[("EVERYGRAPH_MEMORY", bytes)]);
        }
        args.extend(budget.iter().map(String::as_str));
        run(&self.dir, &args)
    }

    /// The refusal of the command at `budget`, or `None` when it completes.
    fn refused(&self, budget: &[String]) -> Option<Value> {
        let out = self.at(budget, &["--json"]);
        let said = stderr(&out);
        match out.status.code() {
            Some(0) => return None,
            Some(4) => {}
            status => panic!("{self} at {budget:?}: {status:?} {said}"),
        }
        let refusal = document(&out);
        schema::check("error", &refusal).unwrap_or_else(|e| panic!("{self}: {e}: {refusal}"));
        assert_eq!(refusal["changed"], false, "{self}: {refusal}");
        // The text names the same ways as the document.
        for way in refusal["ways_forward"].as_array().unwrap() {
            let command = way["command"].as_str().unwrap();
            assert!(said.contains(command), "{self}: {command} not in {said}");
        }
        Some(refusal)
    }

    /// Follows every budget that the refusal at `given` names and that is not in `seen`, as it
    /// is typed and to the byte, until each completes: in one try where nothing says that it
    /// may be refused again, else in at most `tries`, each above the one before.
    fn follow(&self, given: &Named, tries: usize, seen: &mut BTreeSet<Vec<String>>) {
        if !seen.insert(given.words.clone()) {
            return;
        }
        let Some(refusal) = self.refused(&given.words) else {
            return;
        };
        assert!(
            given.may_need_more && tries > 1,
            "{self} is refused at {given:?}: {refusal}"
        );
        let named = named(&refusal, self.variable);
        assert!(!named.is_empty(), "{self} at {given:?}: {refusal}");
        let above = |way: &Named| way.bytes > given.bytes || way.words.len() > given.words.len();
        assert!(named.iter().all(above), "{self} at {given:?}: {refusal}");
        if let Some(smallest) = refusal["smallest_budget_bytes"].as_u64() {
            let exact = named.iter().find(|way| way.bytes == smallest);
            let exact = exact.unwrap_or_else(|| panic!("{self}: {refusal}"));
            if seen.insert(vec![format!("{smallest} is the smallest")]) {
                self.is_smallest(exact.bytes, &refusal);
            }
        }
        for way in &named {
            self.follow(way, tries - 1, seen);
        }
    }

    /// The command completes at `smallest`, a run within what its plan gives it beside the
    /// open graph, and is refused with the same budget one byte below it.
    fn is_smallest(&self, smallest: u64, refusal: &Value) {
        let memory = |bytes: u64| ["--memory".to_owned(), format!("{bytes}B")];
        let below = (self.refused(&memory(smallest - 1)))
            .unwrap_or_else(|| panic!("{self} runs one byte below {refusal}"));
        assert_eq!(below["smallest_budget_bytes"], smallest, "{self}: {below}");
        // What a run counts at a checkpoint, its dry run does not know.
        if self.args[0] == "run" && refusal["when"].is_null() {
            for (bytes, fits) in [(smallest, true), (smallest - 1, false)] {
                let out = self.at(&memory(bytes), &["--dry-run", "--json"]);
                let plan = document(&out);
                assert_eq!(plan["fits"], fits, "{self}: {plan}");
                assert_eq!(out.status.code(), Some(if fits { 0 } else { 4 }), "{self}");
                if fits {
                    let done = document(&self.at(&memory(bytes), &["--json"]));
                    let peak = done["meta"]["run"]["peak_memory_bytes"].as_u64();
                    assert!(peak <= Some(run_bytes(&plan)), "{self}: {peak:?}, {plan}");
                }
            }
        }
    }

    /// Runs the case from a budget that holds nothing, within `tries`.
    fn completes(&self, tries: usize) {
        let nothing = Named {
            words: vec!["--memory".into(), "1B".into()],
            bytes: 1,
            may_need_more: true,
        };
        self.follow(&nothing, tries, &mut BTreeSet::new());
    }
}

impl std::fmt::Display for Case {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} in {}", self.args.join(" "), self.dir.display())
    }
}

/// The budgets that the ways forward of `refusal` name, with `EVERYGRAPH_MEMORY` for a command
/// that only the `variable` gives one: each as it is typed, rounded, and to the byte.
fn named(refusal: &Value, variable: bool) -> Vec<Named> {
    let ways = refusal["ways_forward"].as_array().unwrap().iter();
    let budgets = ways.filter_map(|way| Some((way, way["needs_bytes"].as_u64()?)));
    let named = budgets.flat_map(|(way, bytes)| {
        let command = way["command"].as_str().unwrap();
        assert_eq!(
            command.starts_with("EVERYGRAPH_MEMORY="),
            variable,
            "{refusal}"
        );
        let command = command.replace("EVERYGRAPH_MEMORY=", "--memory ");
        let note = way["note"].as_str().unwrap();
        let typed = Named {
            words: command.split(' ').map(str::to_owned).collect(),
            bytes,
            may_need_more: note.contains(';'),
        };
        let mut exact = typed.clone();
        let memory = exact.words.iter().position(|word| word == "--memory");
        let memory = memory.map(|at| exact.words[at + 1] = format!("{bytes}B"));
        std::iter::once(typed).chain(memory.map(|()| exact))
    });
    named.collect()
}

/// Makes `u.eg`, undirected, of 40,000 integers 63 apart, and `d.eg`, directed, of as many
/// names with a weight, where a third of the pairs repeat, in `dir`: an open graph of each
/// holds some hundred kilobytes, and no list is long.
fn graphs(dir: &Path) {
    let n = 40_000_u64;
    let far = |i: u64| (i * 7 + 1) % n;
    let numbers = (0..n).map(|i| format!("{} {}\n", i * 63, far(i) * 63));
    std::fs::write(dir.join("u.txt"), numbers.collect::<String>()).unwrap();
    let names = (0..n).map(|i| format!("n{i},n{},{}\n", far(i), i % 64 + 1));
    let again = (0..n).step_by(3).map(|i| format!("n{i},n{},1\n", far(i)));
    let head = std::iter::once("source,target,weight\n".to_owned());
    let text = head.chain(names).chain(again).collect::<String>();
    std::fs::write(dir.join("d.csv"), text).unwrap();
    for args in [
        &["ingest", "u.txt", "--undirected"][..],
        &["ingest", "d.csv", "--directed", "--weight", "weight"],
    ] {
        let out = run(dir, args);
        assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    }
}

/// The commands of `--help`, each with what its own usage says it must be given, and with each
/// flag that the usage names: `export GRAPH --out FILE`, `verify FILE`, `verify FILE --deep`.
fn commands_of(dir: &Path) -> Vec<(Vec<String>, bool)> {
    let help = stdout(&run(dir, &["--help"]));
    let listed = help.split("Commands\n").nth(1).unwrap();
    let listed = listed.split("\n\n").next().unwrap();
    let names = listed
        .lines()
        .map(|line| line.split_whitespace().next().unwrap());
    let mut commands = Vec::new();
    for name in names {
        let help = stdout(&run(dir, &[name, "--help"]));
        let variable = !help.contains("  --memory SIZE");
        let usage = format!("everygraph {name} ");
        let usage = help
            .lines()
            .find_map(|line| line.trim().strip_prefix(&usage));
        let usage = usage.unwrap_or_else(|| panic!("{name}: {help}"));
        let (must, may): (Vec<&str>, Vec<&str>) = usage
            .split_whitespace()
            .partition(|word| !word.contains(['[', ']']));
        let must: Vec<String> = [name]
            .iter()
            .chain(&must)
            .map(|w| (*w).to_owned())
            .collect();
        let flags = may
            .iter()
            .filter_map(|word| word.strip_prefix('[')?.strip_suffix(']'));
        for flag in flags.filter(|flag| flag.starts_with("--") && *flag != "--json") {
            commands.push(([&must[..], &[flag.to_owned()]].concat(), variable));
        }
        commands.push((must, variable));
    }
    commands
}

/// The case of `args`, a command of `commands_of`, on `graph` of `dir`, in a directory of its own.
fn case(dir: &Path, name: &str, (args, variable): (Vec<String>, bool), graph: &str) -> Case {
    let own = dir.join(name);
    std::fs::create_dir_all(&own).unwrap();
    Case {
        fresh: vec![(dir.join(graph), own.join("g.eg"))],
        dir: own,
        args,
        variable,
    }
}

/// `info`, `export` to each format, `verify`, shallow and deep, `compact`: each command that
/// works on a graph and runs no operation completes at the second try, for what it takes is
/// known before it starts.
#[test]
fn every_command_on_a_graph_completes_at_the_budget_that_its_refusal_names() {
    let dir = support::dir("budgets", "commands");
    graphs(&dir);
    let mut seen = BTreeSet::new();
    for (words, variable) in commands_of(&dir) {
        // The operations and the ingests have tables of their own.
        if ["run", "explain", "ingest"].contains(&words[0].as_str()) {
            continue;
        }
        let outputs = match words.iter().any(|word| word == "--out") {
            true => &["e.csv", "e.json", "e.arrow", "e.parquet"][..],
            false => &["-"],
        };
        for (output, graph) in outputs.iter().flat_map(|o| [(o, "u.eg"), (o, "d.eg")]) {
            let mut args = words.clone();
            let out = args.iter().position(|word| word == "--out");
            for (i, word) in args.iter_mut().enumerate() {
                match word.as_str() {
                    "FILE" if out.is_some_and(|out| i == out + 1) => *word = (*output).to_owned(),
                    "FILE" | "GRAPH" => *word = "g.eg".to_owned(),
                    _ => {}
                }
            }
            if out.is_some() {
                args.push("--overwrite".to_owned());
            }
            let name = format!("{}{output}-{graph}", words.join(""));
            case(&dir, &name, (args, variable), graph).completes(3);
        }
        seen.insert(words[0].clone());
    }
    assert!(seen.len() >= 4, "{seen:?}");
}

/// Every call of the registry on `graph`, whose node `node` it takes, with its rows in a
/// document and, one kind a call, ranked or in a file: it completes at the budgets that its
/// refusals name.
fn every_operation(name: &str, graph: &str, node: &str) {
    let dir = support::dir("budgets", name);
    graphs(&dir);
    let usage = document(&run(&dir, &["--json-usage"]));
    let outputs = [
        &["--top", "20000"][..],
        &["--out", "r.csv", "--overwrite"],
        &["--out", "r.parquet", "--overwrite"],
    ];
    let mut ran = 0;
    for op in usage["operations"].as_array().unwrap() {
        let flags = op["flags"].as_array().unwrap().iter();
        let variants = std::iter::once(None).chain(flags.map(|f| f[1]["option"].as_str()));
        for flag in variants {
            let mut args = vec!["run", op["name"].as_str().unwrap(), "g.eg"];
            let params = op["params"].as_array().unwrap().iter();
            args.extend(params.filter(|p| p.get("argument").is_some()).map(|_| node));
            args.extend(flag);
            let what = format!("{}{}", args[1], flag.unwrap_or_default());
            let of = |more: &[&str]| {
                let args = [&args[..], more].concat();
                let args = args.into_iter().map(str::to_owned).collect();
                case(&dir, &what, (args, false), graph)
            };
            let plain = of(&[]);
            let out = plain.at(&["--memory".into(), "1GB".into()], &["--json"]);
            if out.status.code() == Some(2) {
                assert_eq!(document(&out)["error"], "Unsupported", "{plain}");
                continue;
            }
            plain.completes(5);
            of(outputs[ran % outputs.len()]).completes(5);
            ran += 1;
        }
    }
    assert!(ran >= 7, "{ran} ran");
}

#[test]
fn every_operation_on_an_undirected_graph_completes_at_the_budget_that_is_named() {
    every_operation("undirected", "u.eg", "63");
}

#[test]
fn every_operation_on_a_directed_graph_completes_at_the_budget_that_is_named() {
    every_operation("directed", "d.eg", "n1");
}

/// The holders of each stage of a plan document but the opening, by stage, with the
/// bytes the plan counts for each: its most, or its least when it is elastic or has no
/// bound.
fn stages(plan: &Value) -> BTreeMap<String, Vec<(String, u64)>> {
    let mut stages: BTreeMap<String, Vec<(String, u64)>> = BTreeMap::new();
    for h in plan["holders"].as_array().unwrap() {
        let stage = h["stage"].as_str().unwrap();
        if stage == "opening" {
            continue;
        }
        // An elastic holder takes what the budget leaves, up to its most.
        let most = h["most_bytes"].as_u64();
        let planned = most.unwrap_or_else(|| h["least_bytes"].as_u64().unwrap());
        let name = h["name"].as_str().unwrap().to_owned();
        stages
            .entry(stage.to_owned())
            .or_default()
            .push((name, planned));
    }
    stages
}

/// The most the run of a plan document holds in the ledger beside the open graph: its
/// largest stage before the stage after the run, without the graph's holder and the
/// memory outside the ledger.
fn run_bytes(plan: &Value) -> u64 {
    stages(plan)
        .iter()
        .filter(|(stage, _)| *stage != "result")
        .map(|(_, holders)| {
            holders
                .iter()
                .filter(|(name, _)| name != "graph indexes" && name != "memory outside the ledger")
                .map(|(_, bytes)| bytes)
                .sum()
        })
        .max()
        .unwrap()
}

/// Communities count what they need in two steps, and the command says at each what it knows:
/// before the work, the least that gets the run to its first count and what is enough for
/// sure; at the first count, a refusal with both ways, or in more memory a warning that it may
/// still need more; at the second, the exact smallest budget. The run begins at each least and
/// not one byte below it, and ends at each budget that is called enough, or the smallest.
#[test]
fn communities_say_at_each_count_what_they_need() {
    let dir = dir("commands", "counts");
    // 6,000 nodes of no structure: the first quotient graph keeps most of their pairs.
    let mut state = 1_u64;
    let mut next = || {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        state >> 33
    };
    let edges: String = (0..240_000)
        .map(|_| format!("{} {}\n", next() % 6_000, next() % 6_000))
        .collect();
    std::fs::write(dir.join("g.txt"), edges).unwrap();
    let ingest = [
        "ingest",
        "g.txt",
        "--undirected",
        "--duplicates",
        "collapse",
    ];
    assert!(run(&dir, &ingest).status.success());
    let at = |budget: u64| {
        // Each run computes: the file keeps no result.
        let _ = std::fs::remove_file(dir.join("h.eg"));
        std::fs::copy(dir.join("g.eg"), dir.join("h.eg")).unwrap();
        let budget = format!("{budget}");
        let args = [
            "run",
            "communities",
            "h.eg",
            "--threads",
            "1",
            "--json",
            "--memory",
            &budget,
        ];
        let out = run(&dir, &args);
        let said = stderr(&out)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        (out.status.code(), document(&out), said)
    };
    let ways = |doc: &Value| -> Vec<u64> {
        let ways = doc["ways_forward"].as_array().unwrap().iter();
        ways.map(|w| w["needs_bytes"].as_u64().unwrap()).collect()
    };
    let (status, before, _) = at(19_000_000);
    assert_eq!(status, Some(4));
    assert_eq!(before["smallest_budget_bytes"], Value::Null);
    let &[enough, at_least] = ways(&before).as_slice() else {
        panic!("{before}")
    };
    let (status, below, _) = at(at_least - 1);
    assert_eq!((status, &below["when"]), (Some(4), &Value::Null), "{below}");

    let (status, first, _) = at(at_least);
    assert_eq!(
        (status, &first["when"]),
        (Some(4), &"checkpoint".into()),
        "{first}"
    );
    assert_eq!(first["cause"]["named"], "first_count");
    assert_eq!(first["smallest_budget_bytes"], Value::Null);
    let &[safe, goes_on] = ways(&first).as_slice() else {
        panic!("{first}")
    };
    assert!(
        at_least < goes_on && goes_on < safe && safe <= enough,
        "{first}"
    );
    assert_eq!(at(goes_on - 1).1["cause"]["named"], "first_count");

    let warns = "warning: communities may need more than its budget, late in the run.";
    let (status, second, said) = at(goes_on);
    assert!(said.starts_with(warns), "{said}");
    assert_eq!(
        (status, &second["when"]),
        (Some(4), &"checkpoint".into()),
        "{second}"
    );
    assert!(second["cause"]["named"].is_null(), "{second}");
    let smallest = second["smallest_budget_bytes"].as_u64().unwrap();
    assert!(goes_on < smallest && smallest <= safe, "{second}");
    let (status, below, said) = at(smallest - 1);
    assert_eq!(
        (status, &below["smallest_budget_bytes"]),
        (Some(4), &smallest.into())
    );
    assert!(said.starts_with(warns), "{said}");
    for (budget, open) in [(smallest, true), (safe, false), (enough, false)] {
        let (status, done, said) = at(budget);
        assert_eq!(
            (status, done["cached"].as_bool()),
            (Some(0), Some(false)),
            "{done}"
        );
        assert_eq!(said.starts_with(warns), open, "at {budget}: {said}");
    }
}

/// What a call holds beside its run, at the smallest budget its plan names, on a graph
/// whose dictionary and printed rows are larger than the slack: the plan counts all the
/// open graph holds, its dictionary's resident part included, and in a stage after the
/// run the rows the command prints, beside the result and without the run's working
/// memory. So the smallest budget is the open graph and the larger of the run and the
/// rows with the result, not their sum: the call runs at it, with every way of giving
/// its rows, is refused one byte below, and the process allocates no more beside its
/// ledger.
#[test]
fn the_smallest_budget_holds_the_open_graph_and_the_printed_rows() {
    use std::sync::Arc;

    use everygraph_core::{Budget, Memory};
    use everygraph_host::GraphFile;

    // What the process may allocate beyond its ledger: the counted allocator's resolution,
    // a block below `LARGE_BLOCK` that each thread of the run, and the calling thread,
    // may hold without handing it back.
    let slack = |threads: u64| (threads + 1) * everygraph_io::LARGE_BLOCK as u64;
    let dir = dir("commands", "held");
    // 40,000 nodes, more than a batch of printed rows, named by integers 63 apart: a
    // dense dictionary of one bit per integer up to the largest, held in memory whole.
    let n = 40_000_u64;
    let text: String = (0..n)
        .map(|i| format!("{} {}\n", i * 63, (i * 7 + 1) % n * 63))
        .collect();
    std::fs::write(dir.join("g.txt"), text).unwrap();
    let out = run(&dir, &["ingest", "g.txt", "--undirected"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    // What the open graph holds of its budget, opened as the command opens it.
    let (indexes, held) = {
        let path = dir.join("g.eg");
        let budget = Arc::new(Budget::new(u64::MAX));
        let memory = Memory::from(Arc::clone(&budget));
        let (handle, map) = everygraph_host::map(&path).unwrap();
        let file = GraphFile::open(map, Some((path, handle)), &memory).unwrap();
        let indexes = budget.used();
        let _dictionary = file.graph().dictionary(&memory).unwrap();
        (indexes, budget.used())
    };
    // What the rows hold while they are printed (`table::rows_bytes`): a batch of
    // 16,384 rows of 256 bytes, and the order of every row that `--top` ranks; written
    // to a file, also what its writer holds: a CSV file's buffer, and for Parquet more
    // (`Format::bound`).
    let batch = n.min(1 << 14) * 256;
    let buffer = everygraph_io::table::Format::Csv.bound(&[], 0, 0, 0);
    let all = n.to_string();
    let mut after_the_run = 0;
    for call in [
        &["degrees"][..],
        &["pagerank", "--no-weight"],
        &["components"],
    ] {
        // The rows ranked, the 10 rows of a document, and every row written to a file:
        // a batch holds the rows the call shows, not every row of the result. A Parquet
        // file runs at the smallest budget its plan names.
        for (rows, printed) in [
            (&["--top", &all][..], Some(batch + 8 * n)),
            (&[], Some(10 * 256)),
            (&["--out", "rows.csv", "--overwrite"], Some(batch + buffer)),
            (&["--out", "rows.parquet", "--overwrite"], None),
        ] {
            let what = format!("{call:?} {rows:?}");
            // A graph file that keeps no result yet.
            std::fs::remove_file(dir.join("g.eg")).unwrap();
            let out = run(&dir, &["ingest", "g.txt", "--undirected"]);
            assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
            let at = |budget: &str, more: &[&str]| {
                let mut args = vec!["run", call[0], "g.eg", "--memory", budget];
                args.extend(&call[1..]);
                args.extend(more);
                run(&dir, &args)
            };
            let given = |budget: &str, more: &[&str]| at(budget, &[rows, more].concat());
            // The run that computes the result and keeps it, then the run that the file
            // serves, its table as text: each at the smallest budget of its own plan.
            for computed in [true, false] {
                let what = format!("{what}, computed: {computed}");
                let mut refused = document(&given("17MB", &["--json"]));
                // A budget that cannot open the identifiers names a lower bound of the
                // budget that can.
                if refused["smallest_budget_bytes"].is_null() {
                    let least = refused["ways_forward"][0]["needs_bytes"].as_u64().unwrap();
                    refused = document(&given(&least.to_string(), &["--json"]));
                }
                let smallest = refused["smallest_budget_bytes"]
                    .as_u64()
                    .unwrap_or_else(|| panic!("{what}: {refused}"));
                let below = given(&(smallest - 1).to_string(), &["--json"]);
                assert_eq!(below.status.code(), Some(4), "{what}: {}", stderr(&below));
                assert_eq!(
                    document(&below)["smallest_budget_bytes"],
                    smallest,
                    "{what}"
                );
                let smallest = smallest.to_string();
                let dry = [rows, &["--dry-run", "--json"]].concat();
                let plan = document(&at(&smallest, &dry));
                let stages = stages(&plan);
                let graph = &stages[call[0]];
                let kept = graph.iter().any(|(h, _)| h == "kept result");
                assert_eq!(kept, !computed, "{what}: {plan}");
                let (_, counted) = graph.iter().find(|(h, _)| h == "graph indexes").unwrap();
                // The open graph and its identifiers, and nothing of the rows.
                assert_eq!(*counted, held, "{what}: {counted} counted, {held} held");
                // The rows are a holder of the stage after the run, and of no other.
                let result = &stages["result"];
                let rows_of = |stage: &[(String, u64)]| {
                    let rows = stage.iter().find(|(h, _)| h == "rows");
                    rows.map(|(_, bytes)| *bytes)
                };
                assert_eq!(rows_of(graph), None, "{what}: {plan}");
                let counted = rows_of(result).unwrap_or(0);
                match printed {
                    Some(printed) => assert_eq!(counted, printed, "{what}: {plan}"),
                    None => assert!(counted > batch + buffer, "{what}: {plan}"),
                }
                // The smallest budget is the larger stage, each with the memory outside
                // the ledger that the plan counts beside it.
                let total = |stage: &[(String, u64)]| stage.iter().map(|(_, b)| b).sum::<u64>();
                let peak = plan["estimate"]["peak_memory_bytes"]["value"].as_u64();
                let larger = total(graph).max(total(result));
                assert_eq!(peak, Some(larger), "{what}: {plan}");
                assert_eq!(smallest, larger.to_string(), "{what}: {plan}");
                after_the_run += u64::from(total(result) > total(graph));
                // As text, a pipe gets every row: the same rows only where the call
                // names them.
                let text = !computed && !rows.is_empty();
                let out = given(&smallest, if text { &[] } else { &["--json"] });
                assert_eq!(out.status.code(), Some(0), "{what}: {}", stderr(&out));
                if !computed && !text {
                    assert_eq!(document(&out)["cached"], true, "{what}");
                    continue;
                }
                if !computed {
                    let lines = if rows.first() == Some(&"--out") {
                        0
                    } else {
                        n + 1
                    };
                    assert_eq!(stdout(&out).lines().count() as u64, lines, "{what}");
                    continue;
                }
                let done = document(&out);
                assert_eq!(done["cached"], false, "{what}");
                // A document holds the rows asked for with `--top`, else the first 10.
                let returned = if rows.first() == Some(&"--top") {
                    n
                } else {
                    10
                };
                assert_eq!(done["rows_returned"], returned, "{what}");
                let run = &done["meta"]["run"];
                let untracked = run["untracked_peak_bytes"].as_u64().unwrap();
                let slack = slack(run["threads"].as_u64().unwrap());
                // A dictionary the plan left out would not fit the slack.
                assert!(
                    held - indexes > slack,
                    "a dictionary of {} bytes",
                    held - indexes
                );
                assert!(
                    untracked <= slack,
                    "{what}: {untracked} bytes beyond the ledger"
                );
                let peak = run["peak_memory_bytes"].as_u64().unwrap();
                assert!(peak <= run_bytes(&plan), "{what}: {peak}, {plan}");
            }
        }
    }
    // Piped as text, every row is shown: the plan counts a whole batch, and the smallest
    // budget its refusal types holds them.
    let piped = |budget: &str| run(&dir, &["run", "degrees", "g.eg", "--memory", budget]);
    let refused = piped("19MB");
    assert_eq!(refused.status.code(), Some(4), "{}", stderr(&refused));
    let text = stderr(&refused);
    let typed = text
        .lines()
        .find(|l| l.contains("the smallest budget that works"))
        .and_then(|l| l.split_whitespace().nth(1))
        .unwrap_or_else(|| panic!("{text}"));
    let shown = piped(typed);
    assert_eq!(shown.status.code(), Some(0), "{}", stderr(&shown));
    assert_eq!(stdout(&shown).lines().count() as u64, n + 1);
    let in_a_document = document(&run(
        &dir,
        &["run", "degrees", "g.eg", "--memory", "19MB", "--json"],
    ));
    let (whole, ten) = (
        everygraph_host::text::parse_size(typed).unwrap(),
        in_a_document["smallest_budget_bytes"].as_u64().unwrap(),
    );
    assert!(
        whole >= ten + batch - 10 * 256,
        "{whole} for every row, {ten} for 10"
    );
    // The rows with the result are above the run's own memory in some of these calls,
    // and below it in none would leave the stage unchecked.
    assert!(
        after_the_run >= 3,
        "{after_the_run} calls whose peak is after the run"
    );

    // Identifiers of 4,000 bytes, far past the 256 bytes of a row: the plan counts the
    // longest identifier's text in each row of a batch and in the file's writer, so
    // their rows, written to a Parquet file, fit the smallest budget the plan names, and
    // the process allocates no more beside its ledger, computed and served.
    let n = 1000;
    let text: String = (0..n)
        .map(|i| format!("n{i:0>3999} n{:0>3999}\n", (i * 7 + 1) % n))
        .collect();
    std::fs::write(dir.join("long.txt"), text).unwrap();
    let out = run(&dir, &["ingest", "long.txt", "--undirected"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    for computed in [true, false] {
        let at = |budget: &str| {
            let call = [
                "run",
                "pagerank",
                "long.eg",
                "--no-weight",
                "--memory",
                budget,
            ];
            run(
                &dir,
                &[
                    &call[..],
                    &["--out", "long.parquet", "--overwrite", "--json"],
                ]
                .concat(),
            )
        };
        let refused = document(&at("17MB"));
        let smallest = refused["smallest_budget_bytes"]
            .as_u64()
            .unwrap_or_else(|| panic!("computed: {computed}: {refused}"));
        let out = at(&smallest.to_string());
        assert_eq!(
            out.status.code(),
            Some(0),
            "computed: {computed}: {}",
            stderr(&out)
        );
        let done = document(&out);
        assert_eq!(done["cached"], !computed, "{done}");
        if computed {
            let run = &done["meta"]["run"];
            let untracked = run["untracked_peak_bytes"].as_u64().unwrap();
            let slack = slack(run["threads"].as_u64().unwrap());
            assert!(untracked <= slack, "{untracked} bytes beyond the ledger");
        }
    }
}
