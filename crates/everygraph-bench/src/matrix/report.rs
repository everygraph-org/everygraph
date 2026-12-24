// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `everygraph-bench matrix report`: the guarantees of every cell and the comparisons of
//! ADR 0030, from the rows that `tools/matrix.py` writes, of one machine or of several.
//!
//! - **Guarantees**, each a [`Broken`] when it fails, each counted where it is checked:
//!   no OOM; a process runs or refuses (no other exit status, no signal); a refusal names
//!   a smallest budget, and that budget then runs; one byte below a threshold of the
//!   sweep the cell is refused and names that threshold, and at a threshold it runs; one
//!   result hash per graph and operation across budgets, thread counts, regimes, read
//!   modes and machines; the estimates of a sweep monotone in the budget, and a view's
//!   estimate never needing more than its parent's; the process's peak, as the operating system
//!   counts it, not above the budget (the part the budget covers: anonymous on Linux, the
//!   footprint on macOS); a cold cell's runs each started with at most 1% of the file in
//!   the page cache; on Linux, a cold cell of the planner's choice completes under a
//!   hard limit of no more than its peak plus its plan's reserve, in its first run or in
//!   a second run with the same plan, the tight-limit run (ADR 0035, decision 6). The
//!   report takes that limit from the first run's row and lists the cells that no run
//!   checked. The kernel's figures of a cell are run facts: none is checked.
//!   A guarantee broken on a cell of the [`Known`] list names its issue and does not fail
//!   the report.
//! - **Systems**: the row of the table of `docs/ux-contract.md` P-21 that each machine's
//!   cells belong to ([`System`]).
//! - **Comparisons**, recorded and never judged, from timed rows only (not those of a
//!   thresholds subset, which run once): the regret of the chosen plan (the
//!   median over rounds of its time over the time of the fastest plan forced at the same
//!   budget in the same round), the steps in time between neighbouring budgets, and the gap to
//!   the best known implementation from the `references` spec's rows.
//!
//! Times are ratios inside one run of one machine; no absolute time is printed.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use serde::Deserialize;
use serde_json::Value;

use crate::harness::cache::MAX_RESIDENT_FRACTION;
use crate::harness::compare::paired_median;
use crate::harness::extract::median;
use crate::harness::row::Row;
use crate::harness::stats::{CONFIDENCE, Interval};
use crate::harness::units::{human_size, parse_size};

/// A guarantee that a row or a set of rows breaks.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Broken {
    /// Which guarantee.
    pub guarantee: &'static str,
    /// The cell or cells, and what was seen.
    pub detail: String,
    /// The issue of the [`Known`] entry that covers it.
    pub known: Option<String>,
}

/// A guarantee known to break on some cells, for a cause an issue tracks: an entry of
/// `[[known]]` in `bench/matrix.toml`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Known {
    /// The guarantee, as the report names it.
    pub guarantee: String,
    /// The machine's operating system, as `tools/matrix.py` records it (`darwin`).
    pub os: String,
    /// The graphs of the cells.
    pub graphs: Vec<String>,
    /// The operations of the cells.
    pub ops: Vec<String>,
    /// The largest budget it covers, in bytes.
    pub budgets_up_to: u64,
    /// The issue that holds the cause (`#N`).
    pub issue: String,
}

/// A row of the table of `docs/ux-contract.md` P-21 (ADR 0035, decision 8): an entry of
/// `[[system]]` in `bench/matrix.toml`, with the systems it holds. A field left out
/// matches every system.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct System {
    /// The row's system, as P-21 names it.
    pub row: String,
    /// The operating system, as `tools/matrix.py` records it (`linux`, `darwin`).
    pub os: Option<String>,
    /// The architectures, as `tools/matrix.py` records them.
    #[serde(default)]
    pub arch: Vec<String>,
    /// The start of the kernel's release (`6.12.`).
    pub kernel: Option<String>,
    /// The page size.
    pub page_bytes: Option<u64>,
    /// The control-group version.
    pub cgroup: Option<u64>,
    /// The file systems that the data and the scratch may be on.
    #[serde(default)]
    pub file_systems: Vec<String>,
    /// Whether the process ran alone in a control group or a job whose hard limit is its
    /// budget.
    pub limited: Option<bool>,
}

impl System {
    fn holds(&self, r: &Value) -> bool {
        let (machine, system) = (&r["machine"], &r["cell"]["system"]);
        let kernel = system["kernel"].as_str().or(machine["release"].as_str());
        let page = system["page_bytes"]
            .as_u64()
            .or(machine["page_bytes"].as_u64());
        let file_systems = [&system["data_fs"], &system["scratch_fs"]];
        self.os
            .as_ref()
            .is_none_or(|os| machine["os"].as_str() == Some(os))
            && (self.arch.is_empty()
                || self
                    .arch
                    .iter()
                    .any(|a| machine["arch"].as_str() == Some(a)))
            && self
                .kernel
                .as_ref()
                .is_none_or(|k| kernel.is_some_and(|r| r.starts_with(k.as_str())))
            && self.page_bytes.is_none_or(|p| page == Some(p))
            && self
                .cgroup
                .is_none_or(|c| system["cgroup"].as_u64() == Some(c))
            && (self.file_systems.is_empty()
                || file_systems.iter().all(|fs| {
                    fs.is_null() || self.file_systems.iter().any(|f| fs.as_str() == Some(f))
                }))
            && self.limited.is_none_or(|l| limited(r) == l)
    }
}

/// Whether the cell of row `r` ran alone in a control group or a job whose hard limit
/// is its budget, rounded up to a page as `tools/matrix.py` sets it: the limit and the
/// company that the cell saw of itself, or else that its parent set.
fn limited(r: &Value) -> bool {
    let (system, process) = (&r["cell"]["system"], &r["process"]);
    let page = system["page_bytes"].as_u64().unwrap_or(1).max(1);
    let limit = system["limit_bytes"]
        .as_u64()
        .or(process["limit_bytes"].as_u64());
    r["matrix"]["budget_bound"] == true
        && system["alone"] != false
        && limit
            .zip(r["cell"]["budget_bytes"].as_u64())
            .is_some_and(|(l, b)| l <= b.div_ceil(page) * page)
}

/// What `bench/matrix.toml` lists for the report: the known broken cells and the rows
/// of P-21.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Matrix {
    /// The `[[known]]` entries.
    pub known: Vec<Known>,
    /// The `[[system]]` entries, in the order of P-21's table.
    pub systems: Vec<System>,
}

impl Matrix {
    /// The `[[known]]` and `[[system]]` entries of a matrix file.
    ///
    /// # Errors
    ///
    /// The text is not TOML, or an entry lacks a field, has one it should not, or has a
    /// bad size.
    pub fn parse(text: &str) -> Result<Self, String> {
        #[derive(Deserialize)]
        struct File {
            #[serde(default)]
            known: Vec<Entry>,
            #[serde(default)]
            system: Vec<System>,
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Entry {
            guarantee: String,
            os: String,
            graphs: Vec<String>,
            ops: Vec<String>,
            budgets_up_to: String,
            issue: String,
            #[expect(dead_code, reason = "for the reader of the file")]
            cause: String,
        }
        let file: File = toml::from_str(text).map_err(|e| e.to_string())?;
        let known = file
            .known
            .into_iter()
            .map(|e| {
                Ok(Known {
                    budgets_up_to: parse_size(&e.budgets_up_to)?,
                    guarantee: e.guarantee,
                    os: e.os,
                    graphs: e.graphs,
                    ops: e.ops,
                    issue: e.issue,
                })
            })
            .collect::<Result<_, String>>()?;
        Ok(Self {
            known,
            systems: file.system,
        })
    }
}

impl Known {
    fn covers(&self, guarantee: &str, r: &Value) -> bool {
        let is =
            |v: &Value, list: &[String]| v.as_str().is_some_and(|s| list.iter().any(|l| l == s));
        self.guarantee == guarantee
            && r["machine"]["os"].as_str() == Some(self.os.as_str())
            && is(&r["matrix"]["graph"], &self.graphs)
            && is(&r["matrix"]["op"], &self.ops)
            && r["cell"]["budget_bytes"]
                .as_u64()
                .is_some_and(|b| b <= self.budgets_up_to)
    }
}

/// A broken guarantee of row `r`, with the issue of the known entry that covers it.
fn broken_on(known: &[Known], guarantee: &'static str, r: &Value, detail: String) -> Broken {
    Broken {
        guarantee,
        detail,
        known: known
            .iter()
            .find(|k| k.covers(guarantee, r))
            .map(|k| k.issue.clone()),
    }
}

/// The cell a row belongs to, without its role (chosen or forced) and round.
fn cell_key(r: &Value) -> String {
    let m = &r["matrix"];
    format!(
        "{} {} {} {} t={} {} {}",
        r["machine"]["id"].as_str().unwrap_or("?"),
        m["shape"].as_str().unwrap_or("?"),
        m["graph"].as_str().unwrap_or("?"),
        m["op"].as_str().unwrap_or("?"),
        m["threads"].as_str().unwrap_or("default"),
        m["read"].as_str().unwrap_or("buffered"),
        m["budget"].as_str().unwrap_or("default"),
    )
}

fn status(r: &Value) -> &str {
    r["cell"]["status"].as_str().unwrap_or("none")
}

/// A process stopped at its timeout, not killed for memory: an outcome of its own, which
/// checks no OOM up to the timeout and no other guarantee.
fn timed_out(r: &Value) -> bool {
    r["process"]["timed_out"] == true && !killed(r)
}

fn killed(r: &Value) -> bool {
    r["process"]["oom"].as_bool().unwrap_or(false)
        || r["process"]["oom_kills"].as_u64().unwrap_or(0) > 0
}

/// The process's peak that the budget bounds, and what it counts. The budget covers the
/// engine's memory, not the clean pages of a mapped graph, which are the file's and which
/// the system can drop (ADR 0030): so the anonymous peak of its control group on Linux
/// and the peak of its footprint on macOS, where they were measured; else the peak its
/// parent measured, else the peak the process wrote in its own record.
fn process_peak(r: &Value) -> (&str, Option<u64>) {
    if let Some(anon) = r["process"]["anon_peak_bytes"].as_u64() {
        return ("anonymous peak", Some(anon));
    }
    if let Some(footprint) = r["process"]["footprint_peak_bytes"].as_u64() {
        return ("peak footprint", Some(footprint));
    }
    let measured = [&r["process"], &r["cell"]["process"]]
        .into_iter()
        .find(|p| p["peak_bytes"].is_u64());
    measured.map_or(("process peak", None), |p| {
        (
            p["peak_kind"].as_str().unwrap_or("process peak"),
            p["peak_bytes"].as_u64(),
        )
    })
}

fn seconds(r: &Value) -> Option<f64> {
    let all: Vec<f64> = r["cell"]["seconds_all"]
        .as_array()?
        .iter()
        .filter_map(Value::as_f64)
        .collect();
    (!all.is_empty()).then(|| median(&all))
}

/// Why a cold cell's record, `cache`, does not show that every run started cold: the
/// file was not dropped, or the system did not say what it kept, or it kept more than
/// [`MAX_RESIDENT_FRACTION`] of the file.
fn not_cold(cache: &Value) -> Option<String> {
    if cache["evicted"] != true {
        return Some(format!(
            "not evicted ({})",
            cache["error"].as_str().unwrap_or("no eviction recorded")
        ));
    }
    let file = cache["file_bytes"].as_u64().unwrap_or(0);
    for left in cache["resident_bytes"].as_array().into_iter().flatten() {
        match left.as_u64() {
            None => return Some("the system does not say what is cached".into()),
            #[allow(clippy::cast_precision_loss, reason = "a share of byte counts")]
            Some(b) if b as f64 > MAX_RESIDENT_FRACTION * file as f64 => {
                return Some(format!(
                    "{} of {} cached after eviction",
                    human_size(b),
                    human_size(file)
                ));
            }
            Some(_) => {}
        }
    }
    None
}

/// The guarantee of the tight limit of a cold cell of the planner's choice ([`tight_limit`]).
/// The cell completes under a hard limit of no more than that: in its first run where
/// its budget left no more, else in a second run at the same budget and with the same
/// plan (role `tight`). The kernel's memory for the process, and the file pages it
/// cannot drop, have no room there beyond the reserve, so the kernel kills the run.
const TIGHT: &str = "runs under its peak plus its reserve";

/// Whether the cell of row `r` is checked under its tight limit: the first round of a
/// cold cell of the planner's choice that reads edges, under a hard limit. A build has
/// no second run (`bench/README.md`, "The tight-limit run").
fn expects_tight(r: &Value) -> bool {
    r["role"] == "chosen"
        && r["round"] == 1
        && r["matrix"]["cold"] == true
        && r["matrix"]["budget_bound"] == true
        && r["matrix"]["op"] != "build"
        && r["process"]["limit_bytes"].is_u64()
        && !matches!(status(r), "refused" | "usage" | "unsupported")
}

/// The tight limit of a cell, from the row `first` of its first run: its peak, the larger
/// of the anonymous peak that its parent sampled and its ledger's own (a short run ends
/// between two samples), plus the reserve of its plan, rounded up to a page as the
/// kernel's limit is set. None where the run did not complete or its record lacks one.
fn tight_limit(first: &Value) -> Option<u64> {
    let (cell, process) = (&first["cell"], &first["process"]);
    if status(first) != "ok" || killed(first) {
        return None;
    }
    let anon = process["anon_peak_bytes"].as_u64()?;
    let peak = anon.max(cell["ledger_peak_bytes"].as_u64().unwrap_or(0));
    let page = cell["system"]["page_bytes"].as_u64().unwrap_or(1).max(1);
    Some((peak + cell["reserve"]["bytes"].as_u64()?).div_ceil(page) * page)
}

/// Why the tight-limit run of row `r` does not show that its cell runs under its peak
/// plus its reserve, or None: it has no first run that gives its limit, its limit is
/// above that one, it was killed, stopped at its timeout or did not complete, or it ran
/// another plan than its first run.
fn tight_failure(r: &Value, first: Option<&Value>) -> Option<String> {
    let limit = r["process"]["limit_bytes"].as_u64();
    let under = format!(
        "under a limit of {}",
        opt_size(&r["process"]["limit_bytes"])
    );
    let Some((first, tight)) = first.and_then(|f| Some((f, tight_limit(f)?))) else {
        return Some("no first run that gives its limit".into());
    };
    if limit.is_none_or(|l| l > tight) {
        return Some(format!(
            "{under}, above its peak plus its reserve, {}",
            human_size(tight)
        ));
    }
    if killed(r) {
        return Some(format!("killed for memory {under}"));
    }
    if timed_out(r) {
        return Some(format!("stopped at its timeout {under}"));
    }
    if status(r) != "ok" {
        return Some(format!("{} {under}", status(r)));
    }
    let plan = |r: &Value| {
        let c = &r["cell"];
        ["regime", "threads", "read_mode", "estimated_peak_bytes"].map(|k| c[k].clone())
    };
    (plan(r) != plan(first)).then(|| {
        format!(
            "another plan than its first run's: {:?}, not {:?}",
            plan(r),
            plan(first)
        )
    })
}

/// The rows of `rows` by cell, for one role and the first round.
fn first_round<'a>(rows: &'a [Value], role: &str) -> BTreeMap<String, &'a Value> {
    rows.iter()
        .filter(|r| r["kind"] == "cell" && r["role"] == role && r["round"] == 1)
        .map(|r| (cell_key(r), r))
        .collect()
}

/// The cold cells of the planner's choice that no run checked under their tight limit,
/// each with why: the first run did not complete, or it ran under more than its tight
/// limit and has no second run. A second run that failed is a broken guarantee instead.
#[must_use]
pub fn unchecked(rows: &[Value]) -> Vec<String> {
    let second = first_round(rows, "tight");
    rows.iter()
        .filter(|r| r["kind"] == "cell" && expects_tight(r))
        .filter_map(|r| {
            let key = cell_key(r);
            let why = match tight_limit(r) {
                None if status(r) == "ok" => "no peak or no reserve in its record".into(),
                None => "its first run did not complete".into(),
                Some(tight) if r["process"]["limit_bytes"].as_u64() > Some(tight) => {
                    if second.contains_key(&key) {
                        return None;
                    }
                    format!(
                        "it ran under {}, above its peak plus its reserve, {}, and has no second run",
                        opt_size(&r["process"]["limit_bytes"]),
                        human_size(tight)
                    )
                }
                Some(_) => return None,
            };
            Some(format!("{key}: {why}"))
        })
        .collect()
}

/// The broken guarantees of `rows`, sorted, each with its issue when `known` covers it.
#[must_use]
pub fn guarantees(rows: &[Value], known: &[Known]) -> Vec<Broken> {
    verdict(rows, known).1
}

/// How many times each guarantee was checked in `rows`, and the broken ones, sorted.
#[must_use]
#[expect(
    clippy::too_many_lines,
    reason = "one check after another, each in a few lines"
)]
pub fn verdict(rows: &[Value], known: &[Known]) -> (BTreeMap<&'static str, usize>, Vec<Broken>) {
    let mut checked: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut check = |guarantee: &'static str| *checked.entry(guarantee).or_default() += 1;
    let mut broken = BTreeSet::new();
    let cells: Vec<&Value> = rows.iter().filter(|r| r["kind"] == "cell").collect();
    let first = first_round(rows, "chosen");
    let mut hashes: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    for r in &cells {
        let key = cell_key(r);
        let tight = r["role"] == "tight";
        check(if tight { TIGHT } else { "no OOM" });
        // A first run that completed under no more than its tight limit checked it.
        if expects_tight(r) && tight_limit(r) >= r["process"]["limit_bytes"].as_u64() {
            check(TIGHT);
        }
        if !timed_out(r) && !tight {
            check("runs or refuses");
        }
        if tight {
            if let Some(why) = tight_failure(r, first.get(&key).copied()) {
                broken.insert(broken_on(known, TIGHT, r, format!("{key} tight: {why}")));
            }
        } else if killed(r) {
            broken.insert(broken_on(
                known,
                "no OOM",
                r,
                format!(
                    "{key} {}: killed for memory under a limit of {}",
                    r["role"].as_str().unwrap_or(""),
                    opt_size(&r["process"]["limit_bytes"])
                ),
            ));
        } else if timed_out(r) {
            // Its own outcome, counted below.
        } else if r["process"]["exit_code"].as_i64().is_some_and(|c| c != 0)
            // A refusal of the command line (a build) exits with a status of its own.
            && status(r) != "refused"
        {
            broken.insert(broken_on(
                known,
                "runs or refuses",
                r,
                format!(
                    "{key}: exit {} ({})",
                    r["process"]["exit_code"],
                    r["process"]["error"].as_str().unwrap_or("")
                ),
            ));
        } else if let Some(signal) = r["process"]["signal"].as_i64() {
            broken.insert(broken_on(
                known,
                "runs or refuses",
                r,
                format!("{key}: killed by signal {signal}"),
            ));
        }
        // A smallest budget above the machine's memory names a larger machine (P-15): no
        // run on this one can show it.
        let smallest = r["cell"]["refusal"]["smallest_budget_bytes"].as_u64();
        let beyond = smallest
            .zip(r["cell"]["machine"]["total_bytes"].as_u64())
            .is_some_and(|(s, total)| s > total);
        // A build's refusal names the least it needs, not a smallest budget (P-16): the
        // bisection of `tools/matrix.py` finds that.
        if status(r) == "refused"
            && r["role"] == "chosen"
            && !beyond
            && r["matrix"]["op"] != "build"
        {
            check("a refusal's smallest budget runs");
            let ran = smallest.is_some() && {
                cells.iter().any(|o| {
                    o["machine"]["id"] == r["machine"]["id"]
                        && o["matrix"]["graph"] == r["matrix"]["graph"]
                        && o["matrix"]["op"] == r["matrix"]["op"]
                        && o["matrix"]["threads"] == r["matrix"]["threads"]
                        && o["cell"]["asked"]["regime"] == r["cell"]["asked"]["regime"]
                        && o["matrix"]["budget"].as_str().and_then(|b| b.parse().ok()) == smallest
                        && (status(o) == "ok" || timed_out(o))
                        && !killed(o)
                })
            };
            if !ran {
                broken.insert(broken_on(
                    known,
                    "a refusal's smallest budget runs",
                    r,
                    format!(
                        "{key}: names {}, which did not run",
                        smallest.map_or_else(|| "no budget".into(), human_size)
                    ),
                ));
            }
        }
        // A threshold of the sweep: one byte below a smallest budget it is refused and
        // names that budget; at a threshold it runs.
        let threshold = r["matrix"]["threshold_bytes"].as_u64();
        match (r["matrix"]["expect"].as_str(), threshold) {
            (Some("refused"), Some(t)) => {
                check("refused one byte below a threshold, naming it");
                if status(r) != "refused" || smallest != Some(t) {
                    broken.insert(broken_on(
                        known,
                        "refused one byte below a threshold, naming it",
                        r,
                        format!(
                            "{key} {}: {}, naming {} for a threshold of {}",
                            r["role"].as_str().unwrap_or(""),
                            status(r),
                            smallest.map_or_else(|| "no budget".into(), human_size),
                            human_size(t)
                        ),
                    ));
                }
            }
            (Some("runs"), Some(t)) if !timed_out(r) => {
                check("runs at a threshold");
                if status(r) != "ok" {
                    broken.insert(broken_on(
                        known,
                        "runs at a threshold",
                        r,
                        format!(
                            "{key} {}: {} at {} ({})",
                            r["role"].as_str().unwrap_or(""),
                            status(r),
                            human_size(t),
                            r["matrix"]["threshold"].as_str().unwrap_or("?")
                        ),
                    ));
                }
            }
            _ => {}
        }
        if let (Some(h), "ok") = (r["cell"]["hash"].as_str(), status(r)) {
            check("the same bits");
            // A result depends on the iterations of an operation that iterates.
            let iterations = r["cell"]["iterations"]
                .as_u64()
                .map_or_else(String::new, |n| format!(" iterations={n}"));
            let what = format!(
                "{} {}{iterations}",
                r["matrix"]["graph"].as_str().unwrap_or("?"),
                r["matrix"]["op"].as_str().unwrap_or("?")
            );
            // The first cell of each hash in key order, whatever the order of the rows.
            let first = hashes
                .entry(what)
                .or_default()
                .entry(h.to_owned())
                .or_insert_with(|| key.clone());
            if key < *first {
                first.clone_from(&key);
            }
        }
        if r["cell"]["cache"].is_object() {
            check("a cold cell starts cold");
            if let Some(why) = not_cold(&r["cell"]["cache"]) {
                broken.insert(broken_on(
                    known,
                    "a cold cell starts cold",
                    r,
                    format!("{key} {}: {why}", r["role"].as_str().unwrap_or("")),
                ));
            }
        }
        let budget = r["cell"]["budget_bytes"].as_u64();
        let (kind, peak) = process_peak(r);
        if let (Some(b), Some(p), Some(true)) =
            (budget, peak, r["matrix"]["budget_bound"].as_bool())
        {
            check("the process within its budget");
            if p > b {
                broken.insert(broken_on(
                    known,
                    "the process within its budget",
                    r,
                    format!(
                        "{key}: {kind} {} over a budget of {}",
                        human_size(p),
                        human_size(b)
                    ),
                ));
            }
        }
    }
    for (what, seen) in hashes.iter().filter(|(_, s)| s.len() > 1) {
        let cases: Vec<String> = seen
            .iter()
            .map(|(h, k)| format!("{} in {k}", h.chars().take(12).collect::<String>()))
            .collect();
        broken.insert(Broken {
            guarantee: "the same bits",
            detail: format!("{what}: {}", cases.join("; ")),
            known: None,
        });
    }
    for r in rows.iter().filter(|r| r["kind"] == "sweep") {
        let series = format!(
            "{} {} {}",
            r["machine"]["id"].as_str().unwrap_or("?"),
            r["matrix"]["graph"].as_str().unwrap_or("?"),
            r["matrix"]["op"].as_str().unwrap_or("?"),
        );
        for (guarantee, list) in [
            ("estimates monotone in the budget", "violations"),
            (
                "a view's estimate never above its parent's",
                "view_violations",
            ),
        ] {
            let Some(found) = r["sweep"][list].as_array() else {
                continue;
            };
            check(guarantee);
            for v in found {
                let view = v["view"]
                    .as_str()
                    .map_or_else(String::new, |v| format!("the {v}: "));
                broken.insert(Broken {
                    guarantee,
                    detail: format!(
                        "{series}: {view}{} ({} to {})",
                        v["what"].as_str().unwrap_or("?"),
                        v["from"],
                        v["to"]
                    ),
                    known: None,
                });
            }
        }
    }
    (checked, broken.into_iter().collect())
}

/// The cells at a threshold that ran another plan than the threshold's: the process
/// planned with another share of its limit than the sweep's (ADR 0030, "The
/// thresholds"). Each still checked the guarantees at that budget.
#[must_use]
pub fn other_plans(rows: &[Value]) -> Vec<String> {
    rows.iter()
        .filter(|r| {
            r["kind"] == "cell" && status(r) == "ok" && r["matrix"]["threshold_regime"].is_string()
        })
        .filter(|r| {
            r["cell"]["regime"] != r["matrix"]["threshold_regime"]
                || r["cell"]["threads"] != r["matrix"]["threshold_threads"]
        })
        .map(|r| {
            format!(
                "{} {} ({}): ran {} on {} threads, the threshold's is {} on {}",
                cell_key(r),
                r["role"].as_str().unwrap_or(""),
                r["matrix"]["threshold"].as_str().unwrap_or("?"),
                r["cell"]["regime"].as_str().unwrap_or("?"),
                r["cell"]["threads"],
                r["matrix"]["threshold_regime"].as_str().unwrap_or("?"),
                r["matrix"]["threshold_threads"],
            )
        })
        .collect()
}

/// Whether a row is timed: a row of a thresholds subset runs once and checks
/// guarantees only, and a cell that ran beside others (`jobs` above 1) shared the
/// cores, the drive and the memory bus with them (ADR 0030).
fn timed(r: &Value) -> bool {
    r["matrix"]["kind"] != "thresholds" && r["matrix"]["jobs"].as_u64().unwrap_or(1) <= 1
}

/// One row of the regret table.
#[derive(Clone, Debug, PartialEq)]
pub struct Regret {
    /// The cell.
    pub cell: String,
    /// The regime the planner chose.
    pub chosen: String,
    /// The fastest forced plan of the cell: the one the chosen plan is slowest against.
    pub best: String,
    /// The rounds that timed both the chosen plan and the best.
    pub rounds: usize,
    /// The median over those rounds of the chosen plan's time over the best plan's.
    pub ratio: f64,
    /// The rank interval of that median (`compare::paired_median`).
    pub interval: Interval,
}

/// The regret of every cell that timed the chosen plan and at least one forced plan in
/// the same round. Each round timed every plan of the cell once, so a round gives one
/// paired ratio chosen / forced, and drift between rounds weighs on both sides alike, as
/// in the regression gate (`harness::compare`).
#[must_use]
pub fn regrets(rows: &[Value]) -> Vec<Regret> {
    type Rounds = BTreeMap<u64, f64>;
    let mut by: BTreeMap<String, BTreeMap<String, Rounds>> = BTreeMap::new();
    let mut chosen_regime: BTreeMap<String, String> = BTreeMap::new();
    for r in rows
        .iter()
        .filter(|r| r["kind"] == "cell" && status(r) == "ok" && timed(r))
    {
        let (Some(role), Some(round), Some(s)) =
            (r["role"].as_str(), r["round"].as_u64(), seconds(r))
        else {
            continue;
        };
        let key = cell_key(r);
        if role == "chosen" {
            let regime = r["cell"]["regime"].as_str().unwrap_or("?");
            chosen_regime.insert(key.clone(), regime.to_owned());
        }
        by.entry(key)
            .or_default()
            .entry(role.to_owned())
            .or_default()
            .insert(round, s);
    }
    by.into_iter()
        .filter_map(|(cell, roles)| {
            let chosen = roles.get("chosen")?;
            let (best, rounds, (ratio, interval)) = roles
                .iter()
                .filter(|(role, _)| role.starts_with("forced:"))
                .filter_map(|(role, times)| {
                    let ratios: Vec<f64> = chosen
                        .iter()
                        .filter_map(|(round, c)| Some(c / times.get(round)?))
                        .collect();
                    Some((role, ratios.len(), paired_median(&ratios, CONFIDENCE)?))
                })
                .max_by(|a, b| a.2.0.total_cmp(&b.2.0))?;
            Some(Regret {
                chosen: chosen_regime.get(&cell).cloned().unwrap_or_default(),
                best: best.clone(),
                rounds,
                ratio,
                interval,
                cell,
            })
        })
        .collect()
}

/// One step between neighbouring budgets of the chosen plan.
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    /// The machine, shape, graph, operation, threads and read mode.
    pub series: String,
    /// The smaller budget and its regime.
    pub below: (u64, String),
    /// The larger budget and its regime.
    pub above: (u64, String),
    /// Median time at the larger budget over the median at the smaller one.
    pub ratio: f64,
}

/// The largest step of each series of the chosen plan across its measured budgets.
#[must_use]
pub fn steps(rows: &[Value]) -> Vec<Step> {
    type Points = BTreeMap<u64, (String, Vec<f64>)>;
    let mut series: BTreeMap<String, Points> = BTreeMap::new();
    for r in rows
        .iter()
        .filter(|r| r["kind"] == "cell" && r["role"] == "chosen" && status(r) == "ok" && timed(r))
    {
        let (Some(b), Some(s)) = (r["cell"]["budget_bytes"].as_u64(), seconds(r)) else {
            continue;
        };
        if r["matrix"]["budget"] == "default" {
            continue;
        }
        let m = &r["matrix"];
        // A cold run reads its file from the drive: a step is timed between runs that
        // start alike.
        let key = format!(
            "{} {} {} {} t={} {}{}",
            r["machine"]["id"].as_str().unwrap_or("?"),
            m["shape"].as_str().unwrap_or("?"),
            m["graph"].as_str().unwrap_or("?"),
            m["op"].as_str().unwrap_or("?"),
            m["threads"].as_str().unwrap_or("default"),
            m["read"].as_str().unwrap_or("buffered"),
            if m["cold"] == true { " cold" } else { "" },
        );
        let point = series.entry(key).or_default().entry(b).or_default();
        point.0 = r["cell"]["regime"].as_str().unwrap_or("?").to_owned();
        point.1.push(s);
    }
    series
        .into_iter()
        .filter_map(|(key, points)| {
            let points: Vec<(u64, String, f64)> = points
                .into_iter()
                .map(|(b, (regime, t))| (b, regime, median(&t)))
                .collect();
            points
                .windows(2)
                .map(|w| (w, w[1].2 / w[0].2))
                .max_by(|a, b| a.1.max(1.0 / a.1).total_cmp(&b.1.max(1.0 / b.1)))
                .map(|(w, ratio)| Step {
                    series: key.clone(),
                    below: (w[0].0, w[0].1.clone()),
                    above: (w[1].0, w[1].1.clone()),
                    ratio,
                })
        })
        .collect()
}

/// One gap to the best known implementation, from the `references` spec.
#[derive(Clone, Debug, PartialEq)]
pub struct Gap {
    /// Graph, kernel, precision and threads.
    pub case: String,
    /// The fastest other tool.
    pub best: String,
    /// Everygraph's median over the best other tool's median, of the primary metric.
    pub ratio: f64,
}

/// Everygraph against the fastest other tool on each graph, kernel, precision and thread
/// count of the `references` rows: same algorithm, precision, threads, storage and
/// measurement level, as that spec runs them.
#[must_use]
pub fn gaps(references: &[Row]) -> Vec<Gap> {
    let mut by: BTreeMap<String, BTreeMap<String, Vec<f64>>> = BTreeMap::new();
    for r in references.iter().filter(|r| r.counts()) {
        let (Some(graph), Some(kernel), Some(tool)) = (
            r.conditions.get("graph"),
            r.conditions.get("kernel"),
            r.conditions.get("tool"),
        ) else {
            continue;
        };
        let Some(v) = r.metric(&r.primary) else {
            continue;
        };
        let precision = r.conditions.get("precision").map_or("", String::as_str);
        let case = format!("{graph} {kernel} {precision} t={}", r.threads);
        by.entry(case)
            .or_default()
            .entry(tool.clone())
            .or_default()
            .push(v);
    }
    by.into_iter()
        .filter_map(|(case, tools)| {
            let ours = median(tools.get("Everygraph")?);
            let (best, theirs) = tools
                .iter()
                .filter(|(t, _)| t.as_str() != "Everygraph")
                .map(|(t, v)| (t.clone(), median(v)))
                .min_by(|a, b| a.1.total_cmp(&b.1))?;
            Some(Gap {
                case,
                best,
                ratio: ours / theirs,
            })
        })
        .collect()
}

/// The P-9 error of the peak estimate: `(actual − value) / actual`, the actual being the
/// ledger's peak; `0` when both are 0, `-` when either is missing.
fn estimate_error(cell: &Value) -> String {
    #[allow(clippy::cast_precision_loss, reason = "a ratio of byte counts")]
    match (
        cell["ledger_peak_bytes"].as_u64(),
        cell["estimated_peak_bytes"].as_u64(),
    ) {
        (Some(0), Some(0)) => "0".into(),
        (Some(a), Some(e)) if a > 0 => format!("{:+.3}", (a as f64 - e as f64) / a as f64),
        _ => "-".into(),
    }
}

/// What the process's peak `peak` holds beyond the peak of its ledger and the freed blocks
/// that the page backend keeps; `-` when a figure is missing.
fn beyond_held(cell: &Value, peak: Option<u64>) -> String {
    match (peak, cell["held_peak_bytes"].as_u64()) {
        (Some(peak), Some(held)) => human_size(peak.saturating_sub(held)),
        _ => "-".into(),
    }
}

/// How cold the runs of one cold cell and role started, from the `cache` of their
/// records: the most of the file still cached after eviction, over every round and
/// repetition.
fn page_cache(records: &[&Value]) -> String {
    let mut most: Option<(u64, u64)> = None;
    for c in records.iter().map(|r| &r["cell"]["cache"]) {
        if !c.is_object() {
            continue;
        }
        if c["evicted"] != true {
            let why = c["error"].as_str().unwrap_or("no eviction recorded");
            return format!("**not evicted** ({why})");
        }
        let file = c["file_bytes"].as_u64().unwrap_or(0);
        for left in c["resident_bytes"].as_array().into_iter().flatten() {
            let Some(left) = left.as_u64() else {
                return "the system does not say what is cached".into();
            };
            most = Some(most.map_or((left, file), |(m, f)| (m.max(left), f.max(file))));
        }
    }
    match most {
        #[allow(clippy::cast_precision_loss, reason = "a share of byte counts")]
        Some((left, file)) if file > 0 => format!(
            "at most {} ({:.1}%)",
            human_size(left),
            left as f64 / file as f64 * 100.0
        ),
        Some((left, _)) => format!("at most {}", human_size(left)),
        None => "-".into(),
    }
}

fn cells_checked(rows: &[Value]) -> usize {
    rows.iter().filter(|r| r["kind"] == "cell").count()
}

/// The kernel's peaks of a cell's scope and the reserve of its plan with its terms, as
/// the report's cells table shows them: run facts, which no guarantee reads.
fn kernel(r: &Value) -> String {
    let (process, reserve) = (&r["process"], &r["cell"]["reserve"]);
    let three = |a: &Value, b: &Value, c: &Value| {
        if a.is_null() {
            "-".into()
        } else {
            format!("{} ({}, {})", opt_size(a), opt_size(b), opt_size(c))
        }
    };
    format!(
        "{} | {}",
        three(
            &process["kernel_peak_bytes"],
            &process["pagetables_peak_bytes"],
            &process["slab_reclaimable_peak_bytes"]
        ),
        three(
            &reserve["bytes"],
            &reserve["page_tables_bytes"],
            &reserve["index_bytes"]
        )
    )
}

/// The row of P-21's table that each machine's cells belong to, by the first entry of
/// `systems` that holds the system they ran on: `(machine, system, row)` and the cells.
/// A cell whose process recorded no system (a build: the command line records none yet)
/// is left out.
fn system_rows(rows: &[Value], systems: &[System]) -> BTreeMap<(String, String, String), usize> {
    let mut found = BTreeMap::new();
    for r in rows
        .iter()
        .filter(|r| r["kind"] == "cell" && r["cell"]["system"].is_object())
    {
        let (m, s) = (&r["machine"], &r["cell"]["system"]);
        let text = |v: &Value| v.as_str().map_or_else(|| v.to_string(), str::to_owned);
        let system = format!(
            "{} {}, kernel {}, pages of {}, cgroup v{}, data on {}, scratch on {}, {}",
            text(&m["os"]),
            text(&m["arch"]),
            s["kernel"]
                .as_str()
                .or(m["release"].as_str())
                .unwrap_or("?"),
            opt_size(&s["page_bytes"]),
            text(&s["cgroup"]),
            text(&s["data_fs"]),
            text(&s["scratch_fs"]),
            if limited(r) {
                "alone under its budget"
            } else {
                "not alone under its budget"
            }
        );
        let row = systems
            .iter()
            .find(|e| e.holds(r))
            .map_or_else(|| "none".to_owned(), |e| e.row.clone());
        *found.entry((text(&m["id"]), system, row)).or_default() += 1;
    }
    found
}

fn opt_size(v: &Value) -> String {
    v.as_u64().map_or_else(|| "-".into(), human_size)
}

/// `rows` in one order, whatever the order they were written in: cells that run at once
/// end in any order.
fn in_order(rows: &[Value]) -> Vec<Value> {
    let mut rows = rows.to_vec();
    rows.sort_by_cached_key(|r| {
        (
            r["kind"].as_str().unwrap_or("").to_owned(),
            cell_key(r),
            r["role"].as_str().unwrap_or("").to_owned(),
            r["round"].as_u64(),
            r.to_string(),
        )
    });
    rows
}

/// The report: per cell its outcome, peaks and guarantees; then the broken guarantees
/// (the known ones with their issue), the regret, step and gap tables, the default-budget
/// cells, how cold each cold cell started, and what went through the rate limiter on the
/// slow drive.
#[must_use]
pub fn text(rows: &[Value], references: &[Row], matrix: &Matrix) -> String {
    let known = &matrix.known;
    let rows = &in_order(rows);
    let mut out = String::new();
    let machines: BTreeSet<String> = rows
        .iter()
        .map(|r| {
            let m = &r["machine"];
            format!(
                "{}: {} {} {}, {} threads, {}",
                m["id"].as_str().unwrap_or("?"),
                m["os"].as_str().unwrap_or("?"),
                m["arch"].as_str().unwrap_or("?"),
                m["cpu"].as_str().unwrap_or("?"),
                m["threads"],
                opt_size(&m["memory_bytes"])
            )
        })
        .collect();
    let _ = writeln!(
        out,
        "# Validation matrix\n\nExploratory: counts, peaks, bits, refusals and ratios inside one run (ADR 0030).\n"
    );
    for m in &machines {
        let _ = writeln!(out, "- {m}");
    }
    let _ = writeln!(
        out,
        "\n## Cells\n\nThe estimate's error is (ledger peak − estimate) / ledger peak (ux-contract P-9). The kept blocks are the peak of the freed blocks that the page backend kept during the run. No plan estimates them: the ledger counts them as held and has them given back before a reservation passes its limit, so a process's peak may pass its estimate by them. The column after them is what the process's peak holds beyond the most that its ledger and they held at one moment.\n\nThe limit is the hard limit of the cell's process: its budget, or in a tight-limit run (role `tight`) the peak of the cell's first run plus its plan's reserve. The kernel's column is the peaks of `kernel`, `pagetables` and `slab_reclaimable` in the cell's `memory.stat` (Linux), each sampled on its own; the reserve's is the reserve of the cell's plan and its terms for the page tables and the page cache's index (ux-contract P-21). Both are run facts: no figure is checked against a term (ADR 0035, decision 6).\n\n| cell | role | threshold | status | regime | threads | budget | limit | estimate | ledger peak | error | process peak | kept blocks | beyond ledger and kept | kernel (page tables, reclaimable slab) | reserve (page tables, index) | read |\n|---|---|---|---|---|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|"
    );
    let mut cells: Vec<&Value> = rows.iter().filter(|r| r["kind"] == "cell").collect();
    cells.sort_by_key(|r| {
        (
            cell_key(r),
            r["role"].as_str().unwrap_or("").to_owned(),
            r["round"].as_u64(),
        )
    });
    cells.dedup_by(|a, b| cell_key(a) == cell_key(b) && a["role"] == b["role"]);
    for r in &cells {
        let c = &r["cell"];
        let state = if killed(r) {
            "oom"
        } else if timed_out(r) {
            "timed out"
        } else {
            status(r)
        };
        let (peak_kind, peak) = process_peak(r);
        let _ = writeln!(
            out,
            "| {} | {} | {} | {state} | {} | {} | {} | {} | {} | {} | {} | {} {} | {} | {} | {} | {} |",
            cell_key(r),
            r["role"].as_str().unwrap_or(""),
            match (
                r["matrix"]["threshold"].as_str(),
                r["matrix"]["expect"].as_str()
            ) {
                (Some(t), Some("refused")) => format!("one byte below: {t}"),
                (Some(t), _) => t.to_owned(),
                _ => "-".into(),
            },
            c["regime"].as_str().unwrap_or("-"),
            c["threads"],
            opt_size(&c["budget_bytes"]),
            opt_size(&r["process"]["limit_bytes"]),
            opt_size(&c["estimated_peak_bytes"]),
            opt_size(&c["ledger_peak_bytes"]),
            estimate_error(c),
            peak_kind,
            peak.map_or_else(|| "-".into(), human_size),
            opt_size(&c["kept_peak_bytes"]),
            beyond_held(c, peak),
            kernel(r),
            opt_size(&c["read"]["bytes"]),
        );
    }
    let (checked, broken) = verdict(rows, known);
    let sweeps = rows.iter().filter(|r| r["kind"] == "sweep").count();
    let _ = writeln!(
        out,
        "\n## Guarantees\n\n{} cell rows and {sweeps} sweeps checked; {} broken, {} of them known.\n\n| guarantee | checked | broken | known |\n|---|--:|--:|--:|",
        cells_checked(rows),
        broken.len(),
        broken.iter().filter(|b| b.known.is_some()).count()
    );
    for (guarantee, n) in &checked {
        let of = broken.iter().filter(|b| b.guarantee == *guarantee);
        let _ = writeln!(
            out,
            "| {guarantee} | {n} | {} | {} |",
            of.clone().count(),
            of.filter(|b| b.known.is_some()).count()
        );
    }
    let at = rows
        .iter()
        .filter(|r| r["kind"] == "cell" && r["matrix"]["threshold_regime"].is_string())
        .count();
    let other = other_plans(rows);
    let skipped: Vec<&Value> = rows.iter().filter(|r| r["kind"] == "skipped").collect();
    let late: Vec<&&Value> = cells.iter().filter(|r| timed_out(r)).collect();
    let loose = unchecked(rows);
    let _ = writeln!(
        out,
        "\n{} of {at} cells at a threshold ran another plan than the threshold's; {} cells were not run; {} cells timed out, which checks no OOM up to the timeout and nothing else (a second run under a tight limit that timed out breaks its guarantee); {} cold cells of the planner's choice were not checked under their tight limit.\n",
        other.len(),
        skipped.len(),
        late.len(),
        loose.len()
    );
    for l in &loose {
        let _ = writeln!(out, "- not checked under its tight limit: {l}");
    }
    for r in &late {
        let _ = writeln!(
            out,
            "- timed out: {} {} after {:.0} s",
            cell_key(r),
            r["role"].as_str().unwrap_or(""),
            r["process"]["wall_seconds"].as_f64().unwrap_or(0.0)
        );
    }
    for o in &other {
        let _ = writeln!(out, "- another plan: {o}");
    }
    for r in &skipped {
        let _ = writeln!(
            out,
            "- not run: {} {} ({}): {}",
            cell_key(r),
            r["role"].as_str().unwrap_or(""),
            r["matrix"]["threshold"].as_str().unwrap_or("?"),
            r["why"].as_str().unwrap_or("?")
        );
    }
    let _ = writeln!(out);
    for b in &broken {
        let known = b
            .known
            .as_ref()
            .map_or_else(String::new, |issue| format!(" (known: {issue})"));
        let _ = writeln!(out, "- **{}**: {}{known}", b.guarantee, b.detail);
    }
    let _ = writeln!(
        out,
        "\n## Systems\n\nThe row of the table of ux-contract P-21 that the cells of each machine belong to: the first row whose system holds the one they ran on (`[[system]]` of `bench/matrix.toml`).\n\n| machine | system | P-21 row | cells |\n|---|---|---|--:|"
    );
    for ((machine, system, row), n) in system_rows(rows, &matrix.systems) {
        let _ = writeln!(out, "| {machine} | {system} | {row} | {n} |");
    }
    let beside = rows
        .iter()
        .filter(|r| r["kind"] == "cell" && r["matrix"]["jobs"].as_u64().unwrap_or(1) > 1)
        .count();
    let _ = writeln!(
        out,
        "\n## Regret (chosen plan over the fastest forced plan at the same budget, paired by round)\n\nOnly rows of a run with `--jobs 1` are timed: cells that run at once share the cores, the drive and the memory bus. {beside} cell rows ran beside other cells.\n\nEach round timed every plan of a cell once, in alternating order. The ratio is the median of the per-round ratios chosen / forced, against the forced plan whose median is largest; the interval is the rank interval of that median, 95% from 6 rounds, else [min, max] at the confidence shown.\n\n| cell | chosen | best | rounds | ratio | interval |\n|---|---|---|--:|--:|---|"
    );
    for r in regrets(rows) {
        let i = r.interval;
        let _ = writeln!(
            out,
            "| {} | {} | {} | {} | {:.3} | [{:.3}, {:.3}] at {:.1}% |",
            r.cell,
            r.chosen,
            r.best,
            r.rounds,
            r.ratio,
            i.low,
            i.high,
            i.confidence * 100.0
        );
    }
    let _ = writeln!(
        out,
        "\n## Steps (largest between neighbouring budgets, chosen plan)\n\n| series | below | above | time above / below |\n|---|---|---|--:|"
    );
    for s in steps(rows) {
        let _ = writeln!(
            out,
            "| {} | {} {} | {} {} | {:.3} |",
            s.series,
            human_size(s.below.0),
            s.below.1,
            human_size(s.above.0),
            s.above.1,
            s.ratio
        );
    }
    let _ = writeln!(out, "\nPlan steps of the sweeps (estimates, not runs):\n");
    for r in rows.iter().filter(|r| r["kind"] == "sweep") {
        for f in r["sweep"]["findings"].as_array().into_iter().flatten() {
            let _ = writeln!(
                out,
                "- {} {} {}: {} ({} to {})",
                r["machine"]["id"].as_str().unwrap_or("?"),
                r["matrix"]["graph"].as_str().unwrap_or("?"),
                r["matrix"]["op"].as_str().unwrap_or("?"),
                f["what"].as_str().unwrap_or("?"),
                opt_size(&f["from"]),
                opt_size(&f["to"])
            );
        }
    }
    let _ = writeln!(
        out,
        "\n## Gap to the best known implementation (`references` rows)\n"
    );
    let gaps = gaps(references);
    if gaps.is_empty() {
        let _ = writeln!(out, "No `references` rows given (`--references`).");
    } else {
        let _ = writeln!(
            out,
            "| graph kernel precision threads | fastest other tool | Everygraph / it |\n|---|---|--:|"
        );
        for g in gaps {
            let _ = writeln!(out, "| {} | {} | {:.3} |", g.case, g.best, g.ratio);
        }
    }
    let _ = writeln!(
        out,
        "\n## Default budget\n\n| cell | held by another process | available at start | budget chosen | status |\n|---|--:|--:|--:|---|"
    );
    for r in cells.iter().filter(|r| r["role"] == "default") {
        let _ = writeln!(
            out,
            "| {} | {} | {} | {} | {} |",
            cell_key(r),
            opt_size(&r["matrix"]["held_bytes"]),
            opt_size(&r["cell"]["machine"]["available_bytes"]),
            opt_size(&r["cell"]["budget_bytes"]),
            if killed(r) { "oom" } else { status(r) }
        );
    }
    let _ = writeln!(
        out,
        "\n## Cold start\n\nThe kernel charges the page cache of a file, and the index it keeps of it, to the control group that reads the file first, and keeps the index there. So a cell that checks a memory bound on the edges it reads (the planner's choice at a threshold and its tight-limit run, the mapped and the streamed regime forced, every cell at a grid's smallest budget and on the slow drive) reads a private copy of its graph file that no other process maps, and starts each run with it out of the page cache: the cell closes its map, drops the file with `posix_fadvise(DONTNEED)`, checks with `cachestat` or `mincore` what is left, and opens it again (ADR 0030). The other cells (a refusal, the in-memory regime forced, the other thread counts at the largest threshold, a default budget, a grid's cells above the smallest budget) read the graph's own file as the page cache holds it. The last column is the most of the file still cached after eviction, over every round; a cell killed for memory or stopped at its timeout prints no record.\n\n| cell | role | status | cached after eviction |\n|---|---|---|---|"
    );
    let mut cold: BTreeMap<(String, &str), Vec<&Value>> = BTreeMap::new();
    for r in rows
        .iter()
        .filter(|r| r["kind"] == "cell" && r["matrix"]["cold"] == true)
    {
        let role = r["role"].as_str().unwrap_or("");
        cold.entry((cell_key(r), role)).or_default().push(r);
    }
    for ((key, role), runs) in &cold {
        let state = if runs.iter().any(|r| killed(r)) {
            "oom"
        } else if runs.iter().any(|r| timed_out(r)) {
            "timed out"
        } else {
            status(runs[0])
        };
        let _ = writeln!(out, "| {key} | {role} | {state} | {} |", page_cache(runs));
    }
    let _ = writeln!(
        out,
        "\n## Slow drive\n\nPositional reads (a streamed plan's buffered or direct reads) go through the rate limiter. Mapped reads are not slowed: that would take copying the file into anonymous memory, which the budget counts. Instead every run on the slow drive starts cold (above), so a run that reads the map reads from the drive at the drive's own speed, not at the limit.\n\n| cell | role | regime | read mode | limit | through the limiter (first round) |\n|---|---|---|---|--:|--:|"
    );
    let mut slow: BTreeMap<(String, &str), Vec<&Value>> = BTreeMap::new();
    for r in rows.iter().filter(|r| {
        r["kind"] == "cell" && r["cell"]["asked"]["read_rate"].is_u64() && status(r) == "ok"
    }) {
        let role = r["role"].as_str().unwrap_or("");
        slow.entry((cell_key(r), role)).or_default().push(r);
    }
    for ((key, role), runs) in &slow {
        let c = &runs[0]["cell"];
        let limited = match (c["read"]["bytes"].as_u64(), c["read"]["rate"].as_f64()) {
            (Some(b), Some(rate)) if b > 0 => {
                #[allow(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "a rate for display"
                )]
                let rate = human_size(rate as u64);
                format!("{} at {rate}/s", human_size(b))
            }
            _ => "-".into(),
        };
        let _ = writeln!(
            out,
            "| {key} | {role} | {} | {} | {}/s | {limited} |",
            c["regime"].as_str().unwrap_or("-"),
            c["read_mode"].as_str().unwrap_or("-"),
            opt_size(&c["asked"]["read_rate"]),
        );
    }
    out
}
