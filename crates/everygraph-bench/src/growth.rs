// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The check of growth: how the work of each operation grows with the graph.
//!
//! The work is the user instructions of the whole call, `everygraph run NAME GRAPH`, in all
//! its threads. The load of the machine hardly changes them, so the check needs no quiet
//! machine. For each operation and family of graphs, the exponent is the slope of the
//! logarithm of the instructions over the logarithm of the edges, by least squares over the
//! sizes of the family: 1 is work in proportion to the graph. What the same call costs on a
//! graph of one edge is taken off first.
//!
//! The operations are those of the registry ([`operations`]), and the build of the graph
//! ([`BUILD`]). `bench/growth.toml` has the graphs and the limit of each exponent. An
//! operation without a limit is an error, never a pass. So is a machine that gives no
//! counter of instructions, as most virtual ones.

use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead as _, BufReader, BufWriter, ErrorKind, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use everygraph_kernels::operation::{Entry, Type, Value};
use serde::Deserialize;

use crate::datasets::Generator;

/// The name of the build of a graph among the operations.
pub const BUILD: &str = "ingest";

/// The word of a call that stands for a node: the first one of the rows that a list has.
const NODE: &str = "NODE";

/// The status of a shell whose command SIGXCPU ended.
const OUT_OF_CPU: i32 = 128 + 24;

/// A call of fewer instructions is made [`CALLS`] times, and the least count is kept: a thread
/// that waits for another adds some to a count, which only a short call shows.
const SHORT: u64 = 1 << 30;
const CALLS: usize = 5;

/// `bench/growth.toml`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Growth {
    /// The most CPU seconds of one call, in all its threads. A call that needs more counts as
    /// one that does not end. The load of the machine changes them little.
    cpu_seconds: u32,
    /// The graphs of each family, from the smallest.
    families: BTreeMap<String, Vec<Generator>>,
    /// The largest exponent of each operation, on each family.
    limits: BTreeMap<String, BTreeMap<String, f64>>,
    /// The cases that are above their limit, or do not end, for a cause that an issue holds.
    #[serde(default)]
    known: Vec<Known>,
}

/// A case that an open issue holds.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Known {
    operation: String,
    family: String,
    issue: u32,
}

/// An operation as the check calls it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Operation {
    /// Its name, then the flag that selects it.
    pub name: String,
    /// Its name on the command line.
    command: &'static str,
    /// The words after `everygraph run NAME GRAPH`, [`NODE`] among them.
    words: Vec<String>,
    /// Whether it runs on a directed graph only.
    directed: bool,
}

/// The operations of `entries`, each called at its defaults. One that starts at a node starts
/// at the first that has a neighbour.
///
/// # Errors
///
/// An operation has a parameter without a default that is no node.
pub fn operations(entries: &[&'static Entry]) -> Result<Vec<Operation>, String> {
    entries
        .iter()
        .map(|e| {
            let nodes = e
                .params
                .iter()
                .filter(|p| matches!(p.ty, Type::Node) && p.default.is_none());
            let call = e
                .call(nodes.clone().map(|p| (p.name, Value::Node(0))))
                .map_err(|why| format!("{}: no call at its defaults: {why:?}", e.name))?;
            let flag = e.flag.map(|f| format!("--{}", f.replace('_', "-")));
            Ok(Operation {
                name: std::iter::once(e.name)
                    .chain(e.flag)
                    .collect::<Vec<_>>()
                    .join(" "),
                command: e.name,
                words: nodes.map(|_| NODE.to_owned()).chain(flag).collect(),
                directed: call.needs(false).is_err(),
            })
        })
        .collect()
}

impl Growth {
    /// The file `text`, for `operations`.
    ///
    /// # Errors
    ///
    /// It is not as this module says; a family has fewer than four sizes; an operation has no
    /// limit on some family, or a limit or a known case is of no operation or no family.
    pub fn parse(text: &str, operations: &[Operation]) -> Result<Self, String> {
        let file: Self = toml::from_str(text).map_err(|e| e.to_string())?;
        let mut wrong = Vec::new();
        for (family, graphs) in &file.families {
            if graphs.len() < 4 {
                wrong.push(format!("the family {family} has fewer than four sizes"));
            }
        }
        let named = |name: &str| name == BUILD || operations.iter().any(|o| o.name == name);
        for name in std::iter::once(BUILD).chain(operations.iter().map(|o| o.name.as_str())) {
            for family in file.families.keys() {
                if file.limit(name, family).is_none() {
                    wrong.push(format!("\"{name}\" has no limit on {family}"));
                }
            }
        }
        let limits = file
            .limits
            .iter()
            .flat_map(|(name, of)| of.keys().map(move |family| (name, family)));
        let known = file.known.iter().map(|k| (&k.operation, &k.family));
        for (name, family) in limits.chain(known) {
            if !named(name) || !file.families.contains_key(family) {
                wrong.push(format!("no case is \"{name}\" on {family}"));
            }
        }
        if wrong.is_empty() {
            Ok(file)
        } else {
            Err(wrong.join("; "))
        }
    }

    fn limit(&self, operation: &str, family: &str) -> Option<f64> {
        self.limits.get(operation)?.get(family).copied()
    }

    /// The verdict on `operation` on `family`, from the edges and the instructions of each of
    /// its calls, `None` for one that did not end.
    #[must_use]
    pub fn judge(&self, operation: &str, family: &str, calls: &[Counted]) -> Verdict {
        let limit = self.limit(operation, family).unwrap_or(f64::NEG_INFINITY);
        let ended: Option<Vec<(u64, u64)>> = calls.iter().map(|&(e, i)| Some((e, i?))).collect();
        let exponent = ended.map(|points| exponent(&points));
        let within = exponent.is_some_and(|x| x <= limit);
        let known = self
            .known
            .iter()
            .find(|k| k.operation == operation && k.family == family);
        let found = match exponent {
            Some(x) => format!("{x:.3}, at most {limit}"),
            None => format!("did not end in {} CPU seconds", self.cpu_seconds),
        };
        let (failed, text) = match (within, known) {
            (true, None) => (false, format!("ok      {found}")),
            (false, None) => (true, format!("FAILED  {found}")),
            (false, Some(k)) => (false, format!("known   {found} (#{})", k.issue)),
            (true, Some(k)) => (
                true,
                format!(
                    "FAILED  {found}: the exception of #{} is not needed any more, remove it",
                    k.issue
                ),
            ),
        };
        Verdict { failed, text }
    }
}

/// What the check says of one operation on one family.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Verdict {
    /// Whether the check is red for it.
    pub failed: bool,
    /// The verdict in words.
    pub text: String,
}

/// The slope of the logarithm of the second count over that of the first, by least squares.
fn exponent(points: &[(u64, u64)]) -> f64 {
    let logs: Vec<(f64, f64)> = points
        .iter()
        .map(|&(x, y)| ((x as f64).ln(), (y as f64).ln()))
        .collect();
    let mean = |of: fn(&(f64, f64)) -> f64| logs.iter().map(of).sum::<f64>() / logs.len() as f64;
    let (mx, my) = (mean(|p| p.0), mean(|p| p.1));
    let rise: f64 = logs.iter().map(|p| (p.0 - mx) * (p.1 - my)).sum();
    rise / logs.iter().map(|p| (p.0 - mx).powi(2)).sum::<f64>()
}

/// What runs the calls of the check.
#[derive(Debug)]
pub struct Runner<'a> {
    /// The command `everygraph`.
    pub program: &'a Path,
    /// A directory of its own, which [`run`] makes and removes.
    pub work: PathBuf,
    /// The threads of each call. The more they are, the more those that wait for work add to
    /// the count.
    pub threads: usize,
}

impl Runner<'_> {
    fn file(&self, name: &str) -> String {
        self.work.join(name).display().to_string()
    }

    /// Writes the rows of `generator` in the directory, and gives their file and the first
    /// node with a neighbour.
    fn write(&self, generator: Generator) -> Result<(String, String), String> {
        let file = self.file("rows.txt");
        self.clear()?;
        let write = || {
            fs::create_dir_all(&self.work)?;
            let mut rows = BufWriter::new(fs::File::create(&file)?);
            generator.write(&mut rows)?;
            rows.flush()?;
            for line in BufReader::new(fs::File::open(&file)?).lines() {
                let line = line?;
                match line.split_once('\t') {
                    Some((u, v)) if u != v => return Ok(u.to_owned()),
                    _ => {}
                }
            }
            Err(std::io::Error::other("no row joins two nodes"))
        };
        let node = write().map_err(|e| format!("{file}: {e}"))?;
        Ok((file, node))
    }

    /// Removes the directory, and what a run that was stopped left there.
    fn clear(&self) -> Result<(), String> {
        match fs::remove_dir_all(&self.work) {
            Err(e) if e.kind() != ErrorKind::NotFound => {
                Err(format!("{}: {e}", self.work.display()))
            }
            _ => Ok(()),
        }
    }

    /// Adds to `calls` the count of each of `operations` on the graph of `generator`, then that
    /// of its build. One that did not end on the graph before is not called.
    fn counts(
        &self,
        growth: &Growth,
        operations: &[Operation],
        generator: Generator,
        calls: &mut [Vec<Counted>],
    ) -> Result<(), String> {
        let (rows, node) = &self.write(generator)?;
        let undirected = self.build(growth, "undirected", rows)?;
        let directed = self.build(growth, "directed", rows)?;
        // All at once: the counts do not depend on what else runs.
        std::thread::scope(|scope| {
            let mut running = Vec::new();
            for (o, of) in operations.iter().zip(&mut *calls) {
                if of.last().is_none_or(|&(_, count)| count.is_some()) {
                    let graph = if o.directed { &directed } else { &undirected };
                    running.push((of, scope.spawn(move || self.call(growth, o, graph, node))));
                }
            }
            for (of, call) in running {
                of.push(call.join().map_err(|_| "a call panicked")??);
            }
            Ok::<(), String>(())
        })?;
        if let Some(builds) = calls.last_mut() {
            builds.push((undirected.edges, Some(undirected.count)));
        }
        self.clear()
    }

    /// Builds the graph of `rows`, which nobody writes to after it: no call keeps its result
    /// there for the next one.
    fn build(&self, growth: &Growth, direction: &str, rows: &str) -> Result<Graph, String> {
        let file = self.file(&format!("{direction}.eg"));
        let args = [
            BUILD,
            rows,
            &format!("--{direction}"),
            "--duplicates",
            "collapse",
            "--json",
            "--out",
            &file,
        ];
        let (count, document) = self
            .count(direction, &args, growth.cpu_seconds)?
            .ok_or_else(|| format!("{BUILD} did not end in {} CPU seconds", growth.cpu_seconds))?;
        let mut only_read = fs::metadata(&file)
            .map_err(|e| format!("{file}: {e}"))?
            .permissions();
        only_read.set_readonly(true);
        fs::set_permissions(&file, only_read).map_err(|e| format!("{file}: {e}"))?;
        Ok(Graph {
            edges: edges(&document)?,
            file,
            count,
        })
    }

    /// Calls `operation` on `graph`, from `node` when it starts at one.
    fn call(
        &self,
        growth: &Growth,
        operation: &Operation,
        graph: &Graph,
        node: &str,
    ) -> Result<Counted, String> {
        let mut args = vec!["run", operation.command, &graph.file];
        args.extend(
            operation
                .words
                .iter()
                .map(|w| if w == NODE { node } else { w }),
        );
        let count = || {
            let ended = self.count(&operation.name, &args, growth.cpu_seconds)?;
            Ok::<_, String>(ended.map(|(count, _)| count))
        };
        let mut least = count()?;
        if least.is_some_and(|c| c < SHORT) {
            for _ in 1..CALLS {
                least = least.min(count()?);
            }
        }
        Ok((graph.edges, least))
    }

    /// The user instructions of the command with `args`, and its output; `None` when it needs
    /// more than `cpu_seconds`. No other call at that time has the name `name`.
    fn count(
        &self,
        name: &str,
        args: &[&str],
        cpu_seconds: u32,
    ) -> Result<Option<(u64, String)>, String> {
        let counts = self.work.join(format!("{name}.count"));
        let mut perf = Command::new("perf");
        perf.args(["stat", "-x,", "-e", "instructions:u", "-o"])
            .arg(&counts)
            // The shell sets the limit, and turns the signal that ends the command into a
            // status: `perf` gives 0 for one.
            .args(["--", "sh", "-c", "ulimit -S -t \"$0\"; \"$@\"; exit $?"])
            .arg(cpu_seconds.to_string())
            .arg(self.program)
            .args(args)
            .arg("--threads")
            .arg(self.threads.to_string());
        let ran = perf
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("cannot run perf, which counts the instructions: {e}"))?;
        if ran.status.code() == Some(OUT_OF_CPU) {
            return Ok(None);
        }
        let said = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim().to_owned();
        if !ran.status.success() {
            return Err(format!(
                "everygraph {}: {}: {}",
                args.join(" "),
                ran.status,
                said(&ran.stderr)
            ));
        }
        let text = fs::read_to_string(&counts).map_err(|e| format!("{}: {e}", counts.display()))?;
        let count = counted(&text).ok_or_else(|| {
            format!("this machine gives no whole count of the user instructions: {text}")
        })?;
        Ok(Some((count, said(&ran.stdout))))
    }
}

/// The count in the output of `perf stat -x,`, when the counter ran all the time.
fn counted(text: &str) -> Option<u64> {
    let line = text.lines().find(|l| l.contains("instructions"))?;
    let fields: Vec<&str> = line.split(',').collect();
    (fields.get(4) == Some(&"100.00")).then(|| fields[0].parse().ok())?
}

/// Runs the check of `growth` on `operations` and gives each line to `say`: one for each case,
/// with its instructions an edge at each size, then the number of cases. Whether it is green.
///
/// # Errors
///
/// A call failed, or the machine cannot count.
pub fn run(
    growth: &Growth,
    operations: &[Operation],
    runner: &Runner<'_>,
    say: &mut dyn FnMut(&str),
) -> Result<bool, String> {
    let names: Vec<&str> = operations
        .iter()
        .map(|o| o.name.as_str())
        .chain([BUILD])
        .collect();
    // What a call costs before it reads anything would hide the growth at the small sizes.
    let mut start = vec![Vec::new(); names.len()];
    runner.counts(growth, operations, Generator::Path { n: 2 }, &mut start)?;
    let mut failed = 0;
    for (family, graphs) in &growth.families {
        let mut calls = vec![Vec::new(); names.len()];
        for &generator in graphs {
            runner.counts(growth, operations, generator, &mut calls)?;
        }
        for ((name, of), start) in names.iter().zip(&mut calls).zip(&start) {
            let start = start[0].1.unwrap_or(0);
            for (_, count) in &mut *of {
                *count = count.map(|c| c.saturating_sub(start).max(1));
            }
            let verdict = growth.judge(name, family, of);
            let each: String = of
                .iter()
                .map(|&(edges, count)| match count {
                    Some(count) => format!(" {:.0}", count as f64 / edges as f64),
                    None => " -".to_owned(),
                })
                .collect();
            say(&format!(
                "{family:<7} {name:<24} {}; instructions an edge:{each}",
                verdict.text
            ));
            failed += usize::from(verdict.failed);
        }
    }
    let cases = names.len() * growth.families.len();
    say(&format!("growth: cases={cases} failed={failed}"));
    Ok(failed == 0)
}

/// The edges of a graph, and the instructions of a call on it, `None` when it did not end.
type Counted = (u64, Option<u64>);

/// A graph file.
struct Graph {
    file: String,
    edges: u64,
    /// The instructions of its build.
    count: u64,
}

/// The edges of the graph that `document` describes, of `everygraph ingest --json`.
fn edges(document: &str) -> Result<u64, String> {
    serde_json::from_str::<serde_json::Value>(document)
        .ok()
        .and_then(|d| d["counts"]["edges"].as_u64())
        .ok_or_else(|| format!("everygraph {BUILD} --json says no edges: {document}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = include_str!("../../../bench/growth.toml");

    fn registry() -> Vec<Operation> {
        operations(&everygraph_engine::operations()).expect("calls at their defaults")
    }

    #[test]
    fn each_operation_of_the_registry_has_a_limit_on_each_family() {
        let all = registry();
        Growth::parse(FILE, &all).expect("bench/growth.toml");
        // A new operation, one that is gone, and a family that one operation leaves out.
        let kcore: String = FILE
            .lines()
            .filter(|l| !l.starts_with("kcore"))
            .map(|l| format!("{l}\n"))
            .collect();
        let missing = Growth::parse(&kcore, &all).expect_err("no limit");
        assert!(
            missing.contains("\"kcore\" has no limit on chain"),
            "{missing}"
        );
        let gone: Vec<Operation> = all.iter().filter(|o| o.name != "kcore").cloned().collect();
        let unknown = Growth::parse(FILE, &gone).expect_err("a limit of nothing");
        assert!(
            unknown.contains("no case is \"kcore\" on rmat"),
            "{unknown}"
        );
    }

    #[test]
    fn an_operation_starts_at_a_node_and_takes_its_flag() {
        let all = registry();
        let of = |name: &str| all.iter().find(|o| o.name == name).expect("an operation");
        assert_eq!(of("bfs").words, [NODE]);
        assert!(!of("components").directed);
        let strong = of("components strong");
        assert_eq!(
            (strong.command, &strong.words[..]),
            ("components", &["--strong".to_owned()][..])
        );
        assert!(strong.directed);
    }

    /// The calls of an operation whose instructions are `work` of the edges.
    fn calls(work: impl Fn(u64) -> u64) -> Vec<Counted> {
        [1_u64 << 16, 1 << 18, 1 << 20, 1 << 22]
            .map(|edges| (edges, Some(work(edges))))
            .to_vec()
    }

    #[test]
    fn a_case_is_red_above_its_limit_or_when_its_exception_is_not_needed() {
        let issue = 7;
        let text = r#"
            cpu_seconds = 60
            families.chain = [{ kind = "path", n = 2 }, { kind = "path", n = 3 },
                              { kind = "path", n = 4 }, { kind = "path", n = 5 }]
            limits.ingest.chain = 1.05
            limits.good.chain = 1.05
            limits.slow.chain = 1.05
            known = [{ operation = "slow", family = "chain", issue = 7 }]
        "#;
        let [good, slow] = ["good", "slow"].map(|name| Operation {
            name: name.to_owned(),
            command: name,
            words: Vec::new(),
            directed: false,
        });
        let growth = Growth::parse(text, &[good, slow]).expect("limits");
        let linear = calls(|m| 300 * m);
        let mut stopped = linear.clone();
        stopped[3].1 = None;
        let judge = |name: &str, of: &[Counted]| {
            let v = growth.judge(name, "chain", of);
            (v.failed, v.text)
        };
        assert_eq!(
            judge("good", &linear),
            (false, "ok      1.000, at most 1.05".to_owned())
        );
        // One more factor, the logarithm of the size, is enough.
        assert!(judge("good", &calls(|m| 300 * m * u64::from(m.ilog2()))).0);
        assert!(
            judge("good", &calls(|m| 300 * m * m.isqrt()))
                .1
                .contains("1.500")
        );
        assert!(judge("good", &stopped).0);
        let (failed, text) = judge("slow", &stopped);
        assert!(
            !failed && text.contains(&format!("did not end in 60 CPU seconds (#{issue})")),
            "{text}"
        );
        assert!(!judge("slow", &calls(|m| m * m)).0);
        let (failed, text) = judge("slow", &linear);
        assert!(
            failed && text.contains(&format!("the exception of #{issue} is not needed any more")),
            "{text}"
        );
    }

    #[test]
    fn a_count_that_is_not_whole_is_none() {
        let line = |count: &str, share: &str| {
            format!("# started\n\n{count},,instructions:u,9,{share},,\n")
        };
        assert_eq!(counted(&line("189370177", "100.00")), Some(189_370_177));
        assert_eq!(
            counted(&line("189370177", "50.02")),
            None,
            "a counter that others used too"
        );
        assert_eq!(counted(&line("<not supported>", "100.00")), None);
        assert_eq!(counted(""), None);
    }
}
