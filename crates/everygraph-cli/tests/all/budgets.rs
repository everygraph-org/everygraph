// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A budget that a refusal names completes what was refused (`docs/ux-contract.md` P-13 to
//! P-15, P-22): every command, every operation of the registry, each kind of output, on an
//! undirected and a directed graph. The commands come from `--help` and the operations from
//! `--json-usage`, so a new one is in the table by its declaration.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Output;

use serde_json::Value;

#[cfg(target_os = "linux")]
use crate::ingest::InMemory;
use crate::ingest::{graph_sections, zstd};
use crate::support::{self, dir, document, run, run_with, schema, stderr, stdout};

/// A command of the table: its words but the budget, typed in a directory of its own.
#[derive(Clone)]
struct Case {
    dir: PathBuf,
    args: Vec<String>,
    /// `EVERYGRAPH_MEMORY` alone sets the budget of a command without `--memory`.
    variable: bool,
    /// The files that each try finds as they were made, each a copy of the other.
    fresh: Vec<(PathBuf, PathBuf)>,
    /// The directory in memory that has the scratch of an ingest, else beside its output.
    in_memory: Option<String>,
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
        if let (Some(root), false) = (&self.in_memory, on_a_disk(budget)) {
            args.extend(["--temp-dir", root]);
        }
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
        // What it needs is told once by each name.
        let holders = refusal["cause"]["parts"]["holders"].as_array();
        let mut told = BTreeSet::new();
        for holder in holders.into_iter().flatten() {
            let name = holder["name"].as_str().unwrap();
            assert!(told.insert(name), "{self}: {name} twice: {refusal}");
        }
        if self.in_memory.is_some() && !on_a_disk(budget) {
            let first = &refusal["ways_forward"][0];
            assert_eq!(first["command"], "--temp-dir DIR", "{self}: {refusal}");
        }
        Some(refusal)
    }

    /// Follows every budget that the refusal at `given` names and that is not in `seen`, as it
    /// is typed and to the byte, until each completes: in one try where nothing says that it
    /// may be refused again, else in at most `tries`, each above the one before. A refusal that
    /// names no budget has the way of scratch on a disk, in the budget given. Each refusal is
    /// put in `refusals`.
    fn follow(
        &self,
        given: &Named,
        tries: usize,
        seen: &mut BTreeSet<Vec<String>>,
        refusals: &mut Vec<Value>,
    ) {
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
        let mut named = named(&refusal, self.variable);
        let above = |way: &Named| way.bytes > given.bytes;
        assert!(named.iter().all(above), "{self} at {given:?}: {refusal}");
        let disk = ["--temp-dir".to_owned(), ".".to_owned()];
        if named.is_empty() && self.in_memory.is_some() && !on_a_disk(&given.words) {
            named.push(given.clone());
            named[0].words.extend(disk);
        } else if on_a_disk(&given.words) {
            for way in &mut named {
                way.words.extend(disk.clone());
            }
        }
        assert!(!named.is_empty(), "{self} at {given:?}: {refusal}");
        if let Some(smallest) = refusal["smallest_budget_bytes"].as_u64() {
            let typed = format!("{smallest}B");
            let exact = named.iter().find(|way| way.words.contains(&typed));
            let exact = exact.unwrap_or_else(|| panic!("{self}: {refusal}"));
            if seen.insert(vec![format!("{smallest} is the smallest")]) {
                self.is_smallest(exact, &refusal);
            }
        }
        refusals.push(refusal);
        for way in &named {
            self.follow(way, tries - 1, seen, refusals);
        }
    }

    /// The command completes at `exact`, a run within what its plan gives it beside the
    /// open graph, and is refused with the same budget one byte below it.
    fn is_smallest(&self, exact: &Named, refusal: &Value) {
        let smallest = exact.bytes;
        let memory = |bytes: u64| {
            let mut words = exact.words.clone();
            words[1] = format!("{bytes}B");
            words
        };
        let below = (self.refused(&memory(smallest - 1)))
            .unwrap_or_else(|| panic!("{self} runs one byte below {refusal}"));
        assert_eq!(below["smallest_budget_bytes"], smallest, "{self}: {below}");
        // What is counted at a checkpoint, a dry run does not know.
        if self.args[0] == "run" && refusal["when"].is_null() {
            for (bytes, fits) in [(smallest, true), (smallest - 1, false)] {
                for (status, plan) in self.plans(&memory(bytes)) {
                    assert_eq!(plan["fits"], fits, "{self}: {plan}");
                    assert_eq!(status, Some(if fits { 0 } else { 4 }), "{self}");
                }
            }
            let (_, plan) = self.plans(&memory(smallest)).swap_remove(0);
            let done = document(&self.at(&memory(smallest), &["--json"]));
            let peak = done["meta"]["run"]["peak_memory_bytes"].as_u64();
            assert!(peak <= Some(run_bytes(&plan)), "{self}: {peak:?}, {plan}");
        }
    }

    /// The plan of the command at `budget`, with the exit status, from each command that gives
    /// it and does nothing: a dry run, and for an operation `explain`.
    fn plans(&self, budget: &[String]) -> Vec<(Option<i32>, Value)> {
        let mut said = Vec::new();
        if ["run", "ingest"].contains(&self.args[0].as_str()) {
            said.push(self.at(budget, &["--dry-run", "--json"]));
        }
        if self.args[0] == "run" {
            let mut explain = self.clone();
            explain.args.retain(|word| word != "--overwrite");
            explain.args[0] = "explain".to_owned();
            said.push(explain.at(budget, &["--json"]));
        }
        said.iter()
            .map(|out| (out.status.code(), document(out)))
            .collect()
    }

    /// Runs the case from a budget that holds nothing, within `tries`; returns its refusals.
    /// Its plans there name the same ways.
    fn completes(&self, tries: usize) -> Vec<Value> {
        let nothing = Named {
            words: vec!["--memory".into(), "1B".into()],
            bytes: 1,
            may_need_more: true,
        };
        let mut refusals = Vec::new();
        self.follow(&nothing, tries, &mut BTreeSet::new(), &mut refusals);
        for (_, plan) in self.plans(&nothing.words) {
            // What opens no graph has no plan, only its refusal.
            let refusal = plan.get("refusal").unwrap_or(&plan);
            for key in ["ways_forward", "smallest_budget_bytes"] {
                assert_eq!(refusal[key], refusals[0][key], "{self}: {plan}");
            }
        }
        refusals
    }
}

/// Whether the scratch is on a disk, for a case that has it in memory.
fn on_a_disk(budget: &[String]) -> bool {
    budget.iter().any(|word| word == "--temp-dir")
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
/// names with a weight, in `dir`, where a third of the pairs of each repeat: an open graph of each
/// holds some hundred kilobytes, and no list is long; and `s.eg`, of three nodes, where what
/// does not grow with the graph is all.
fn graphs(dir: &Path) {
    let n = 40_000_u64;
    let far = |i: u64| (i * 7 + 1) % n;
    let numbers = (0..n).chain((0..n).step_by(3));
    let numbers = numbers.map(|i| format!("{} {}\n", i * 63, far(i) * 63));
    std::fs::write(dir.join("u.txt"), numbers.collect::<String>()).unwrap();
    let names = (0..n).map(|i| format!("n{i},n{},{}\n", far(i), i % 64 + 1));
    let again = (0..n).step_by(3).map(|i| format!("n{i},n{},1\n", far(i)));
    let head = std::iter::once("source,target,weight\n".to_owned());
    let text = head.chain(names).chain(again).collect::<String>();
    std::fs::write(dir.join("d.csv"), text).unwrap();
    // Half of the nodes of each, for a call that takes a set of them.
    let half = |name: &str, step: u64, n: u64| {
        let nodes = (0..n / 2).map(|i| format!("{name}{}\n", i * step));
        nodes.collect::<String>()
    };
    std::fs::write(dir.join("u.eg.nodes"), half("", 63, n)).unwrap();
    std::fs::write(dir.join("d.eg.nodes"), half("n", 1, n)).unwrap();
    std::fs::write(dir.join("s.txt"), "0 1\n1 2\n").unwrap();
    std::fs::write(dir.join("s.eg.nodes"), half("", 1, 3)).unwrap();
    for args in [
        &["ingest", "u.txt", "--undirected"][..],
        &["ingest", "s.txt", "--undirected"],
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
    // The words of a long command go on below it.
    let commands = |line: &&str| line.starts_with("  ") && !line.starts_with("   ");
    let names = listed
        .lines()
        .filter(commands)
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
        let (must, may) = usage.split_at(usage.find('[').unwrap_or(usage.len()));
        let must = std::iter::once(name).chain(must.split_whitespace());
        let must: Vec<String> = must.map(str::to_owned).collect();
        // `[--quick | --deep]`: one flag or the other. An option with a value is no flag.
        let may = may.split(['[', ']', '|']).map(str::trim);
        let flags = may.filter(|flag| flag.starts_with("--") && !flag.contains(' '));
        for flag in flags.filter(|flag| *flag != "--json") {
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
        in_memory: None,
    }
}

/// `info`, `export` to each format, `verify`, shallow and deep, `compact`: each command that
/// works on a graph and runs no operation completes at the second try, for what it takes is
/// known before it starts: of an export, from the statistics and the dictionary of its graph. A
/// map checks each of its phases when it starts: it can be refused once at each of them too.
#[test]
fn every_command_on_a_graph_completes_at_the_budget_that_its_refusal_names() {
    let dir = support::dir("budgets", "commands");
    graphs(&dir);
    let mut seen = BTreeSet::new();
    for (words, variable) in commands_of(&dir) {
        // The operations and the queries, with their plans, and the ingests have tables of their own.
        // `open` works on no graph: it serves a map from its file.
        if ["run", "explain", "query", "ingest", "open"].contains(&words[0].as_str()) {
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
            let mut tries = 2;
            if words[0] == "map" {
                // The phases of the try before are not kept.
                args.push("--recompute".to_owned());
                tries += 4;
            }
            let name = format!("{}{output}-{graph}", words.join(""));
            let case = case(&dir, &name, (args, variable), graph);
            let refusals = case.completes(tries);
            // It says all that it says in any budget: the identifiers of the graph too.
            if words[0] == "info" {
                let named = named(&refusals[0], variable).swap_remove(0).words;
                let any = ["--memory".to_owned(), "1GB".to_owned()];
                let [said, whole] = [&named[..], &any].map(|budget| case.at(budget, &[]).stdout);
                assert!(said == whole && !said.is_empty(), "{case}");
            }
        }
        seen.insert(words[0].clone());
    }
    assert!(seen.len() >= 4, "{seen:?}");
}

/// Every call of the registry on `graph`, whose node `node` it takes, with each of its flags
/// and with a set of nodes for the option that reads one, its rows in a document and, one kind
/// a call, ranked or in a file: it completes at the budgets that its refusals name, at the first
/// of them in one try but for a query, and is refused before its work.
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
        let params = || op["params"].as_array().unwrap().iter();
        let nodes = dir.join(format!("{graph}.nodes")).display().to_string();
        let sets = params().filter(|p| p["type"] == "nodes");
        let sets = sets.filter_map(|p| Some(vec![p["option"].as_str()?, &nodes]));
        let flags = flags.filter_map(|f| Some(vec![f[1]["option"].as_str()?]));
        for options in std::iter::once(Vec::new()).chain(flags).chain(sets) {
            let mut args: Vec<_> = op["command"].as_str().unwrap().split(' ').collect();
            args.push("g.eg");
            // A file of nodes stands in the place of a node.
            let from_file = options.first() == Some(&"--nodes-from");
            let nodes = params().filter(|p| p.get("argument").is_some());
            args.extend(nodes.skip(usize::from(from_file)).map(|_| node));
            let needed = params().filter(|p| p["required"] == true && p["argument"].is_null());
            let needed: Vec<_> = needed.map(|p| p["option"].as_str().unwrap()).collect();
            args.extend(needed.iter().flat_map(|option| [*option, "2"]));
            args.extend(&options);
            let what = format!("{}{}", args[1], options.first().unwrap_or(&""));
            let of = |more: &[&str]| {
                let args = [&args[..], more].concat();
                let args = args.into_iter().map(str::to_owned).collect();
                case(&dir, &what, (args, false), graph)
            };
            let plain = of(&[]);
            let out = plain.at(&["--memory".into(), "1GB".into()], &["--json"]);
            if out.status.code() == Some(2) {
                assert_eq!(document(&out)["error"], "Unsupported", "{plain}");
                // No budget runs it, so none is named.
                let least = plain.at(&["--memory".into(), "1B".into()], &["--json"]);
                assert_eq!(document(&least), document(&out), "{plain}");
                continue;
            }
            for case in [plain, of(outputs[ran % outputs.len()])] {
                // What a query reads is known once the graph is open: the budget that opens it
                // may be refused, and the next one holds the query.
                if args[0] == "query" {
                    case.completes(3);
                    continue;
                }
                let refusals = case.completes(4);
                let first = named(&refusals[0], false).swap_remove(0);
                assert!(case.refused(&first.words).is_none(), "{case}: {first:?}");
                // Only the lists of the next level are not known before the run.
                let before = refusals.iter().all(|refusal| refusal["when"].is_null());
                assert!(before || args[1] == "communities", "{case}: {refusals:?}");
            }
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
fn every_operation_on_a_graph_of_three_nodes_completes_at_the_budget_that_is_named() {
    every_operation("three-nodes", "s.eg", "1");
}

#[test]
fn every_operation_on_a_directed_graph_completes_at_the_budget_that_is_named() {
    every_operation("directed", "d.eg", "n1");
}

/// The nodes of a file are counted by its lines, whose list is made at its size: a budget with
/// room for them holds one more than a power of two too, of lines of two bytes. A node that is
/// given again is counted once in the answer.
#[test]
fn a_long_file_of_nodes_completes_at_the_budget_that_is_named() {
    let dir = support::dir("budgets", "many-nodes");
    graphs(&dir);
    let lines = (1 << 22) + 1;
    std::fs::write(dir.join("ones"), "1\n".repeat(lines)).unwrap();
    let nodes = dir.join("ones").display().to_string();
    let args = ["query", "neighbors", "g.eg", "--nodes-from", &nodes];
    let args = args.map(str::to_owned).to_vec();
    let refusals = case(&dir, "asked", (args, false), "s.eg").completes(3);
    let last = refusals.last().unwrap()["smallest_budget_bytes"].as_u64();
    let least = 4 * lines as u64;
    assert!(last.unwrap() > least, "{refusals:?}");
    assert!(last.unwrap() < 3 * least + (64 << 20), "{refusals:?}");
}

/// A node that the graph does not have is a row too, counted in every column that a graph can have
/// where every row leaves.
#[test]
fn a_file_of_unknown_nodes_completes_at_the_budget_that_is_named() {
    let dir = support::dir("budgets", "unknown-nodes");
    let rows = (0..2_000).map(|i| format!("{i},{},1.5,{i}\n", i + 1));
    let text = ["from,to,weight,time\n".to_owned()].into_iter().chain(rows);
    std::fs::write(dir.join("e.csv"), text.collect::<String>()).unwrap();
    let out = run(&dir, &["ingest", "e.csv", "--out", "g.eg", "--directed"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    for lines in [40_000, 70_000, 100_000, 1_048_577, 1_500_000] {
        std::fs::write(dir.join("unknown"), "zz\n".repeat(lines)).unwrap();
        let nodes = dir.join("unknown").display().to_string();
        let args = ["query", "neighbors", "g.eg", "--nodes-from", &nodes];
        let args = [&args[..], &["--out", "rows.csv", "--overwrite"]].concat();
        let args = args.into_iter().map(str::to_owned).collect();
        let refusals = case(&dir, &lines.to_string(), (args, false), "g.eg").completes(3);
        let last = refusals.last().unwrap()["smallest_budget_bytes"].as_u64();
        assert!(last.unwrap() > 40 * lines as u64, "{lines}: {refusals:?}");
    }
}

/// The rows of a query are held by the query, by what orders them and by what prints or writes
/// them, together: each command runs at the budget that its refusal names, as a document and as
/// it is typed. In Python the opening of the graph takes that budget: a query takes none.
#[test]
fn the_rows_of_a_query_leave_in_the_budget_that_is_named() {
    let dir = support::dir("budgets", "rows-of-a-query");
    // Many lists of one length: their rows take far more than the reader of one of them, and in
    // the graph with a weight and a time they have every column.
    let (hubs, n) = (8_u64, 100_000_u64);
    std::fs::write(dir.join("hubs"), "0\n1\n2\n3\nzz\n4\n5\n6\n7\n").unwrap();
    let nodes = (0..n).map(|v| format!("{v}\n")).collect::<String>();
    std::fs::write(dir.join("all"), nodes).unwrap();
    let [few, all] = ["hubs", "all"].map(|name| dir.join(name).display().to_string());
    let pairs = || (0..hubs).flat_map(|hub| (hubs..n).map(move |v| (hub, v)));
    let weight = |(hub, v)| format!("{hub},{v},{}.5,{v}\n", (v * 7919 + hub) % n);
    let head = ["from,to,weight,time\n".to_owned()].into_iter();
    let weighted = head.chain(pairs().map(weight)).collect::<String>();
    let plain = pairs().map(|(hub, v)| format!("{hub} {v}\n"));
    std::fs::write(dir.join("weighted.csv"), weighted).unwrap();
    std::fs::write(dir.join("plain.txt"), plain.collect::<String>()).unwrap();
    let columns = &["--weight", "weight", "--time", "time"][..];
    for (graph, columns) in [("weighted.csv", columns), ("plain.txt", &[])] {
        let ingest = ["ingest", graph, "--directed"];
        let done = run(&dir, &[&ingest[..], columns].concat());
        assert_eq!(done.status.code(), Some(0), "{}", stderr(&done));
    }
    let one = &["neighbors", "g.eg", "0"][..];
    let few = &["neighbors", "g.eg", "--nodes-from", &few][..];
    let every = &[
        "neighbors",
        "g.eg",
        "--nodes-from",
        &all,
        "--direction",
        "both",
    ][..];
    let between = &[
        "edges-between",
        "g.eg",
        "--nodes-from",
        few[3],
        "--nodes-from",
        &all,
    ][..];
    let hops = &["khop", "g.eg", "0", "--k", "1"][..];
    let file = &["--out", "rows.csv", "--overwrite"][..];
    for (i, (graph, of, how)) in [
        (
            "weighted.eg",
            one,
            &["--top", "40000", "--limit", "70000"][..],
        ),
        ("weighted.eg", one, &["--top", "99000"]),
        ("weighted.eg", few, &["--limit", "100000", "--by", "edges"]),
        ("weighted.eg", few, file),
        ("weighted.eg", every, file),
        (
            "weighted.eg",
            between,
            &["--top", "90000", "--limit", "90000"],
        ),
        ("plain.eg", few, &["--limit", "100000", "--by", "edges"]),
        ("plain.eg", hops, &["--by", "distance"]),
    ]
    .into_iter()
    .enumerate()
    {
        let args = [&["query"][..], of, how].concat();
        let args = args.into_iter().map(str::to_owned).collect();
        let case = case(&dir, &i.to_string(), (args, false), graph);
        let refusals = case.completes(3);
        for refusal in &refusals {
            let way = &refusal["ways_forward"][0];
            let budget = way["command"].as_str().unwrap().replace("--memory ", "");
            let python = format!("eg.open(\"g.eg\", memory=\"{budget}\")");
            assert_eq!(way["python"], python, "{case}: {refusal}");
        }
        let last = refusals.last().unwrap()["smallest_budget_bytes"].as_u64();
        let memory = |size: &str| ["--memory".to_owned(), size.to_owned()];
        let mut typed = case.at(&memory(&format!("{}B", last.unwrap())), &[]);
        // In a pipe more rows leave than in the document.
        if typed.status.code() == Some(4) {
            let said = stderr(&typed);
            let (_, way) = said.split_once("--memory ").unwrap();
            assert!(
                way.contains("the smallest budget that works"),
                "{case}: {said}"
            );
            typed = case.at(&memory(way.split_whitespace().next().unwrap()), &[]);
        }
        assert_eq!(typed.status.code(), Some(0), "{case}: {}", stderr(&typed));
    }
}

/// How long the longest name is, no one knows before the graph is open: here one of 20,000 bytes
/// among 1,000 short ones. A run and an export that write every name say that they may need more than
/// the budget that opens the graph, and are refused once more there, for what then completes. Of
/// integers the first figure is all that they need.
#[test]
fn a_budget_that_opens_a_graph_of_names_says_that_the_run_may_need_more() {
    let dir = support::dir("budgets", "long-name");
    let long = "x".repeat(20_000);
    for (graph, name) in [("names", long.as_str()), ("numbers", "7919")] {
        let of = |i: u64| {
            if graph == "names" {
                format!("n{i}")
            } else {
                i.to_string()
            }
        };
        let rows = (0..1_000).map(|i| format!("{} {}\n", of(i), of(i + 1)));
        let text = rows
            .chain([format!("{} {name}\n", of(0))])
            .collect::<String>();
        std::fs::write(dir.join(format!("{graph}.txt")), text).unwrap();
        let out = run(&dir, &["ingest", &format!("{graph}.txt"), "--undirected"]);
        assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
        for args in [
            &[
                "run",
                "degrees",
                "g.eg",
                "--out",
                "r.parquet",
                "--overwrite",
            ][..],
            &["export", "g.eg", "--out", "e.csv", "--overwrite"],
        ] {
            let words = args.iter().map(|&word| word.to_owned()).collect();
            let what = format!("{graph}-{}", args[0]);
            let refusals = case(&dir, &what, (words, false), &format!("{graph}.eg")).completes(3);
            let note = &refusals[0]["ways_forward"][0]["note"];
            let (said, again) = match graph {
                "names" => ("the run may need more", true),
                _ => ("the run needs about this", false),
            };
            assert_eq!(note, &format!("opens the graph; {said}"), "{what}");
            assert_eq!(refusals.len() > 1, again, "{what}: {refusals:?}");
        }
    }
}

/// What an ingest has just learned when it is refused after its plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Checkpoint {
    /// The plain copy of a compressed input, and a sample of it.
    Copied,
    /// In the middle of its read, that the files of its scratch leave it too little: no
    /// budget is known, and the way is a disk.
    Reading,
    /// The identifiers, which take more than the sample shows.
    Identifiers,
    /// The lists to build: the budget named is the exact smallest.
    Cut,
}

/// The checkpoint of a `refusal` of an ingest, `None` before any work.
fn checkpoint(refusal: &Value) -> Option<Checkpoint> {
    let named = refusal["cause"]["named"].as_str();
    let exact = refusal["smallest_budget_bytes"].is_u64();
    assert_eq!(exact, named == Some("exact"), "{refusal}");
    let checkpoint = match named {
        Some("exact") => Checkpoint::Cut,
        Some("identifiers") => Checkpoint::Identifiers,
        _ if refusal["cause"].is_null() => Checkpoint::Reading,
        _ => Checkpoint::Copied,
    };
    (refusal["when"] == "checkpoint").then_some(checkpoint)
}

/// Writes the input `name` of the table of ingests in `dir`: the rows of its stem, in the
/// format of its extension.
fn input(dir: &Path, name: &str) {
    let few = |n: u64, name: &'static str| {
        (0..n).map(move |i| format!("{name}{} {name}{}\n", i % 1_000, i * 7_919 % 1_000))
    };
    let (stem, format) = name.split_once('.').unwrap();
    let text: String = match stem {
        // 500,000 identifiers.
        "wide" => (0..250_000)
            .map(|i| format!("{i} {}\n", i + 1_000_000))
            .collect(),
        // Most of the edges are in the list of one node, after the sample.
        "hub" => (0..250_000_u64)
            .map(|i| format!("{} {}\n", i % 100_000, (i * 7_919 + 1) % 100_000))
            .chain((0..1_500_000).map(|i| format!("0 {}\n", i % 100_000)))
            .collect(),
        // 1,000 identifiers in the sample, 600,000 after it, and then the list of one.
        "late" => few(2_500_000, "")
            .chain((0..300_000).map(|i| format!("{i} {}\n", i + 1_000_000)))
            .chain((0..1_200_000).map(|i| format!("0 {}\n", i % 100_000)))
            .collect(),
        // Names, 1,000 in the sample and 290,000 between its two parts.
        "between" => few(590_000, "n")
            .chain((0..920_000).map(|i| format!("n0 n{}\n", i % 290_000)))
            .chain(few(511_000, "n"))
            .collect(),
        // 700,000 names, each in any block, with a weight.
        "names" => {
            let mut state = 0x9E37_79B9_7F4A_7C15_u64;
            let mut drawn = || {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state >> 20) % 700_000
            };
            let rows = (0..700_000).map(|i| format!("n{},n{},{}\n", drawn(), drawn(), i % 64));
            std::iter::once("source,target,weight\n".to_owned())
                .chain(rows)
                .collect()
        }
        _ => unreachable!("{name}"),
    };
    let bytes = match format {
        "txt.gz" => {
            let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
            gz.write_all(text.as_bytes()).unwrap();
            gz.finish().unwrap()
        }
        // The copy holds 24 MB of blank lines, which the build does not.
        "txt.zst" => zstd(text.as_bytes(), 24_000_000),
        _ => text.into_bytes(),
    };
    if format != "parquet" {
        return std::fs::write(dir.join(name), bytes).unwrap();
    }
    let csv = format!("{stem}.csv");
    std::fs::write(dir.join(&csv), bytes).unwrap();
    for args in [
        &["ingest", &csv, "--out", "p.eg"][..],
        &["export", "p.eg", "--out", name],
    ] {
        let out = run(dir, args);
        assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    }
}

/// Each ingest of `rows`, an input with its options and the checkpoints that refuse it in one
/// of the budgets on its way, completes at the budgets that its refusals name, with the graph
/// of an ingest in ample memory, and leaves nothing else. The scratch is on a disk, or
/// `in_memory`, where a refusal offers a disk first.
fn every_ingest(name: &str, in_memory: Option<&Path>, rows: &[(&str, &[&str], &[Checkpoint])]) {
    let dir = support::dir("budgets", name);
    for (row, &(file, options, checkpoints)) in rows.iter().enumerate() {
        input(&dir, file);
        let own = dir.join(row.to_string());
        std::fs::create_dir(&own).unwrap();
        let file = format!("../{file}");
        let args = ["ingest", &file, "--out", "g.eg", "--overwrite"];
        let case = Case {
            dir: own.clone(),
            args: args.iter().chain(options).map(|&a| a.to_owned()).collect(),
            variable: false,
            fresh: Vec::new(),
            in_memory: in_memory.map(|root| root.to_str().unwrap().to_owned()),
        };
        let ample = ["--memory".to_owned(), "1GB".to_owned()];
        assert!(case.refused(&ample).is_none(), "{case}");
        let graph = graph_sections(&own.join("g.eg"));
        let refusals = case.completes(5);
        assert!(refusals[0]["when"].is_null(), "{case}: {}", refusals[0]);
        let at: BTreeSet<_> = refusals.iter().filter_map(checkpoint).collect();
        assert_eq!(at, checkpoints.iter().copied().collect(), "{case}");
        assert!(graph_sections(&own.join("g.eg")) == graph, "{case}");
        // What a refused try kept, a try in ample memory goes on from.
        assert!(case.refused(&ample).is_none(), "{case}");
        if in_memory.is_some() {
            let on_a_disk = [&ample[..], &["--temp-dir".to_owned(), ".".to_owned()]].concat();
            assert!(case.refused(&on_a_disk).is_none(), "{case}");
        }
        for (left, count) in [(Some(&*own), 1), (in_memory, 0)] {
            let left = left.map(|dir| std::fs::read_dir(dir).unwrap().count());
            assert!(left.is_none_or(|left| left == count), "{case}: {left:?}");
        }
    }
}

#[test]
fn an_ingest_from_text_completes_at_the_budgets_that_are_named() {
    use Checkpoint::{Cut, Identifiers};
    let rows: [(&str, &[&str], &[_]); 5] = [
        ("wide.txt", &["--threads", "8"], &[]),
        ("wide.txt", &["--ids", "string", "--threads", "1"], &[]),
        ("hub.txt", &["--threads", "8"], &[Cut]),
        ("late.txt", &["--threads", "4"], &[Identifiers, Cut]),
        (
            "names.csv",
            &["--directed", "--weight", "weight"],
            &[Identifiers],
        ),
    ];
    every_ingest("text", None, &rows);
}

#[test]
fn an_ingest_from_a_compressed_or_a_columnar_file_completes_at_the_budgets_that_are_named() {
    use Checkpoint::{Copied, Identifiers};
    let rows: [(&str, &[&str], &[_]); 3] = [
        ("wide.txt.gz", &["--threads", "1"], &[Copied]),
        ("wide.txt.zst", &["--threads", "8"], &[Copied]),
        ("names.parquet", &["--directed"], &[Identifiers]),
    ];
    every_ingest("other", None, &rows);
}

/// The files of the scratch count against the budget (P-18): the plain copy, the runs of the
/// dictionary, the edges of each part.
#[cfg(target_os = "linux")]
#[test]
fn an_ingest_with_its_scratch_in_memory_completes_at_the_budgets_that_are_named() {
    use Checkpoint::{Copied, Cut, Identifiers, Reading};
    let Some(scratch) = InMemory::new("budgets") else {
        return;
    };
    let rows: [(&str, &[&str], &[_]); 5] = [
        ("wide.txt", &["--threads", "8"], &[Cut]),
        ("wide.txt.gz", &["--threads", "1"], &[]),
        ("wide.txt.zst", &["--threads", "1"], &[Copied]),
        ("names.csv", &["--threads", "4"], &[Identifiers]),
        (
            "between.txt",
            &["--directed", "--threads", "1"],
            &[Reading, Cut],
        ),
    ];
    every_ingest("in-memory", Some(&scratch.0), &rows);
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
            // Each later iteration counts again.
            "--quality",
            "low",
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

/// The refusal of a run by its plan, at the budget that the refusal of its opening names.
fn refused_open(at: impl Fn(&str) -> Output) -> Value {
    let opening = document(&at("17MB"));
    assert!(opening["smallest_budget_bytes"].is_null(), "{opening}");
    document(&at(&opening["needs_bytes"].to_string()))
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
    use everygraph_io::MmapSource;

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
    // What the open graph holds of its budget, opened as the command opens it: before its
    // identifiers, and with them. A result that the file keeps adds what checks its blocks.
    let holds = || {
        let path = dir.join("g.eg");
        let budget = Arc::new(Budget::new(u64::MAX));
        let memory = Memory::from(Arc::clone(&budget));
        let (on, file) = everygraph_host::map::<MmapSource>(&path).unwrap();
        let file = GraphFile::open(file, Some((path, on)), &memory).unwrap();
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
    // The first rows are told from the others in 8 bytes for each row. What is printed of
    // `components` is a row for each group, the first of which come first: 8 bytes too, for each
    // number that a group can have. The graph has this many groups.
    let (ranked, groups) = (8 * n, 260);
    for (call, printable) in [
        (&["kcore"][..], n),
        (&["pagerank", "--no-weight"], n),
        (&["components"], groups),
    ] {
        // The rows ranked, the first 10 for a document, and every row written to a file
        // beside them: a batch holds the rows the call shows, not every row of the result. A
        // Parquet file runs at the smallest budget its plan names.
        for (rows, printed) in [
            (&["--top", &all][..], Some(batch + ranked)),
            (&[], Some(10 * 256 + ranked)),
            (
                &["--out", "rows.csv", "--overwrite"],
                Some(batch + buffer + ranked),
            ),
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
                let (indexes, held) = holds();
                let refused = refused_open(|budget| given(budget, &["--json"]));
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
                        printable + 1
                    };
                    assert_eq!(stdout(&out).lines().count() as u64, lines, "{what}");
                    continue;
                }
                let done = document(&out);
                assert_eq!(done["cached"], false, "{what}");
                // A document holds the rows asked for with `--top`, else the first 10.
                let returned = if rows.first() == Some(&"--top") {
                    printable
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
    let refused = piped("20MB");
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
    let in_a_document = refused_open(|budget| {
        let degrees = ["run", "degrees", "g.eg", "--memory", budget, "--json"];
        run(&dir, &degrees)
    });
    let (whole, ten) = (
        everygraph_host::text::parse_size(typed).unwrap(),
        in_a_document["smallest_budget_bytes"].as_u64().unwrap(),
    );
    assert!(
        whole + 8 * n >= ten + batch - 10 * 256,
        "{whole} for every row, {ten} for the first 10"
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
        let refused = refused_open(at);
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

/// A run that the system gives no memory within its budget says so, with the bytes that it asked
/// for and the exit status of memory, and never that the graph file is damaged. The limit of the
/// address space rises until the run ends well: below the first that starts it the loader finds no
/// room for the libraries, or the runtime none for itself, and ends the process.
#[cfg(target_os = "linux")]
#[test]
fn a_run_that_the_system_gives_no_memory_says_so() {
    let dir = dir("commands", "address-space");
    let text: String = (0..250_000)
        .map(|i| format!("{i} {}\n", i + 1_000_000))
        .collect();
    std::fs::write(dir.join("g.txt"), text).unwrap();
    let out = run(&dir, &["ingest", "g.txt", "--undirected"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let limited = |kib: u64| {
        std::process::Command::new("sh")
            .args(["-c", "ulimit -v $0 && exec \"$@\"", &kib.to_string()])
            .arg(env!("CARGO_BIN_EXE_everygraph"))
            .args(["run", "pagerank", "g.eg", "--threads", "1"])
            .args(["--memory", "500MB", "--json"])
            .current_dir(&dir)
            .output()
            .unwrap()
    };
    let mut refused = 0;
    for kib in (1..=1_000).map(|step| step << 12) {
        let out = limited(kib);
        let Some(status) = out.status.code().filter(|&status| status != 127) else {
            continue;
        };
        let done = document(&out);
        if status == 0 {
            break;
        }
        assert_ne!(done["error"], "CorruptFile", "{kib} KiB: {done}");
        if done["error"] == "InsufficientBudget" {
            refused += 1;
            assert_eq!(status, 4, "{done}");
            let asked = done["needs_bytes"].as_u64().unwrap();
            let said = format!("asked for {} for", everygraph_host::text::size(asked));
            assert!(done["why"].as_str().unwrap().contains(&said), "{done}");
            assert_eq!(schema::check("error", &done), Ok(()));
        }
    }
    assert!(
        refused > 0,
        "no limit that the graph opens in and the run does not"
    );
}

/// A run that needs more than its plan counted says both, and that the graph's statistics are
/// what is wrong; `verify --deep`, which it names, finds them. The file is a star whose
/// statistics are those of a path of as many nodes and entries: its plan counts lists of 2,
/// and the hub's has every other node.
#[test]
fn a_run_that_needs_more_than_its_plan_counted_blames_the_statistics() {
    use everygraph_core::ByteSource;
    use everygraph_format::container::{Container, Kind, Writer};
    use everygraph_io::{FileSink, MmapSource};

    const STATISTICS: &str = "adjacency.out.stats";
    let dir = dir("commands", "lying-statistics");
    let ingest = |name: &str, line: &dyn Fn(u32) -> String| {
        let text: String = (1..=300_000).map(line).collect();
        std::fs::write(dir.join(format!("{name}.txt")), text).unwrap();
        let out = run(&dir, &["ingest", &format!("{name}.txt"), "--undirected"]);
        assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
        let source = MmapSource::open(dir.join(format!("{name}.eg"))).unwrap();
        let file = Container::open(source).unwrap();
        let at = file.get(STATISTICS).unwrap();
        file.source()
            .slice(at.offset..at.offset + at.len)
            .unwrap()
            .to_vec()
    };
    let mut lie = ingest("path", &|v| format!("{} {v}\n", v - 1));
    // The words that bind a record to the lists that it was counted from.
    let bound = 16..48;
    lie[bound.clone()].copy_from_slice(&ingest("star", &|v| format!("0 {v}\n"))[bound]);
    let mut file = Writer::update(FileSink::open(dir.join("star.eg")).unwrap()).unwrap();
    file.remove(STATISTICS).unwrap();
    file.add_section(STATISTICS, Kind::ADJACENCY_STATS, &lie, None)
        .unwrap();
    file.commit().unwrap();
    drop(file);
    let pagerank = |memory: &str| {
        let out = run(
            &dir,
            &["run", "pagerank", "star.eg", "--json", "--memory", memory],
        );
        let doc = document(&out);
        assert_eq!(out.status.code(), Some(4), "{doc}");
        assert_eq!(schema::check("error", &doc), Ok(()), "{doc}");
        doc
    };
    let counted = pagerank("19.4MB")["smallest_budget_bytes"]
        .as_u64()
        .unwrap();
    let beyond = pagerank(&counted.to_string());
    let needs = beyond["needs_bytes"].as_u64().unwrap();
    let [least, plan] = [needs, counted].map(everygraph_host::text::size);
    let said = format!("pagerank needs at least {least}, more than its plan counted ({plan}): ");
    assert!(needs > counted && beyond["smallest_budget_bytes"].is_null());
    assert!(
        beyond["why"].as_str().unwrap().starts_with(&said),
        "{beyond}"
    );
    let ways = beyond["ways_forward"].as_array().unwrap();
    let ways: Vec<&str> = ways
        .iter()
        .map(|w| w["command"].as_str().unwrap())
        .collect();
    let [memory, verify] = ways[..] else {
        panic!("{beyond}")
    };
    assert!(memory.starts_with("--memory "), "{beyond}");
    let verify: Vec<&str> = verify.split(' ').skip(1).collect();
    assert_eq!(verify, ["verify", "star.eg", "--deep"]);
    let out = run(&dir, &verify);
    assert_eq!(out.status.code(), Some(5), "{}", stdout(&out));
    let found = format!("{STATISTICS}: its longest list, ");
    assert!(stdout(&out).contains(&found), "{}", stdout(&out));
}
