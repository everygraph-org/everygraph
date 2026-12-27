// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The text of `explain` (`docs/ux-contract.md` § 3.4, `design/preview/explain.md`), whole,
//! drawn from the plan document alone (H-0), for the plans of the preview, made by the
//! planner on the counts of three graphs of the preview and a machine of 16 cores: a plan
//! in memory at the default budget, a plan that streams, a plan that builds the in-lists
//! first, a refusal with its two budgets on either surface, a plan after a run, an
//! experimental operation whose state grows with the entries and the threads, and a plan
//! decided after counting; and the plan and the refusal of a graph of 7 nodes, whole.
//!
//! The goldens are plans of entries declared in the engine's tests
//! (`everygraph-engine/tests/declared`), whose holders are fixed: their text changes only
//! when the planner or its text does. Some figures of theirs are the edge-map framework's,
//! not the entry's: the partial values (`edge_map::blocks`), the readers' buffers (the
//! kernels' batch and a stream's window) and every figure summed from them. `masked` shows those as `#` and keeps the words and
//! the columns of the rest. The plans of the registry's own entries keep the words and the
//! layout of the preview, whatever their figures (`shape`).

#![forbid(unsafe_code)]

use std::num::NonZeroUsize;

use everygraph_core::{Rounding, Storage, SystemMemory};
use everygraph_engine::hints::Hints;
use everygraph_engine::planner::{self, Force, GraphFacts, Machine, Origin, Plan, Request};
use everygraph_engine::run::{Call, RunFacts};
use everygraph_host::explain::explain;
use everygraph_host::message::{self, PythonCall};
use everygraph_host::render::{Event, Surface, render};
use everygraph_host::text::Style;
use everygraph_kernels::operation::{Counted, ListCounts, Value as Arg};
use serde_json::Value;

#[path = "../../../everygraph-engine/tests/declared/mod.rs"]
mod declared;

const GB: u64 = 1_000_000_000;
const MB: u64 = 1_000_000;

/// The text of `explain` of `plan` on `surface`, drawn from its document.
fn text(plan: &Plan, surface: Surface) -> String {
    explain(&everygraph_host::document::plan(plan), surface, true, None)
}

/// The error document of the refusal of `plan`, with its words.
fn refusal(plan: &Plan) -> Value {
    message::refused_document(plan.refusal().unwrap(), PythonCall::Call(plan.call()))
}

/// The text of `key` of a document.
fn words<'a>(doc: &'a Value, key: &str) -> &'a str {
    doc[key].as_str().unwrap()
}

/// The command and the note of each way forward of an error document.
fn ways(doc: &Value) -> Vec<(String, String)> {
    doc["ways_forward"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| (words(w, "command").to_owned(), words(w, "note").to_owned()))
        .collect()
}

/// A machine of 16 cores and 61 GB, 40 GB of it available, in a container of `limit`
/// bytes when there is one.
fn machine(limit: Option<u64>) -> Machine {
    let n = |n| NonZeroUsize::new(n).unwrap();
    Machine {
        cores: n(16),
        hardware_threads: n(32),
        memory: Some(SystemMemory::new(61 * GB, 40 * GB, limit, limit)),
        storage: Some(Storage {
            memory_backed: false,
            free_bytes: Some(500 * GB),
        }),
        pages: Rounding {
            from: 1 << 16,
            page: 1 << 12,
        },
    }
}

/// A graph file `name` of `nodes` nodes and `entries` entries in lists of at most
/// `longest`, whose data part holds `data` bytes, cold in the page cache.
fn file(
    name: &str,
    (nodes, entries, longest): (u32, u64, u32),
    data: u64,
    directed: bool,
) -> GraphFacts {
    let n = u64::from(nodes);
    GraphFacts {
        path: Some(format!("graphs/{name}")),
        bytes: data + 13 * n,
        nodes,
        edges: if directed { entries } else { entries / 2 },
        entries,
        data_bytes: data,
        max_degree: longest,
        directed,
        repeats: false,
        kept: false,
        held: 6 * n,
        opened: 23 * n,
        inn: None,
        in_size: None,
        union_growth: 0,
        hints: Hints::default(),
        in_memory: false,
        read_only: false,
        table_bytes: 0,
        stored: Some(planner::Stored {
            cached: Some(0),
            direct: Ok(()),
        }),
    }
}

/// com-orkut: 3,072,441 nodes, 117,185,083 edges, edges 481 MB.
fn orkut() -> GraphFacts {
    file(
        "com-orkut.eg",
        (3_072_441, 234_370_166, 33_313),
        481 * MB,
        false,
    )
}

/// twitter-2010, directed, without its in-lists (`docs/FINDINGS.md`).
fn twitter() -> GraphFacts {
    file(
        "twitter-2010.eg",
        (41_652_230, 1_468_365_182, 2_997_469),
        5_800 * MB,
        true,
    )
}

fn call(name: &str) -> Call {
    let call = everygraph_engine::call(name, Vec::new()).unwrap();
    // The weight of a call that a user makes without one.
    match call.entry().params.iter().find(|p| p.column) {
        Some(p) => call.with(p.name, p.weight_of(None)).unwrap(),
        None => call,
    }
}

/// The column that weighs the pairs is told from a choice of the same name, and its name,
/// which comes from the file, cannot write to the terminal.
#[test]
fn a_weight_is_named_by_its_column_or_its_choice() {
    use everygraph_host::explain::shown_parameter;
    for (value, shown) in [
        ("pairs", "weight pairs"),
        ("column pairs", "weighted by pairs"),
        ("column a\u{1b}[31m", "weighted by a\\u{1b}[31m"),
    ] {
        assert_eq!(shown_parameter("weight", &value.into()), shown);
    }
}

/// The bytes of a budget as a way forward types it: `39MB`, `1.5GB`.
fn typed_bytes(text: &str) -> u64 {
    let number = text.trim_end_matches(char::is_alphabetic);
    let unit: u64 = match &text[number.len()..] {
        "kB" => 1_000,
        "MB" => 1_000_000,
        "GB" => 1_000_000_000,
        other => panic!("a unit: {other}"),
    };
    let (whole, tenths) = number.split_once('.').unwrap_or((number, "0"));
    whole.parse::<u64>().unwrap() * unit + tenths.parse::<u64>().unwrap() * unit / 10
}

/// The plan of `name` on `graph`, with the budget `memory` given, else the default.
fn plan(name: &str, graph: &GraphFacts, limit: Option<u64>, memory: Option<u64>) -> Plan {
    plan_of(&call(name), graph, limit, memory)
}

/// The plan of `call` on `graph`, with the budget `memory` given, else the default.
fn plan_of(call: &Call, graph: &GraphFacts, limit: Option<u64>, memory: Option<u64>) -> Plan {
    let request = Request {
        memory: memory.map(|m| (m, Origin::Argument)),
        ..Request::default()
    };
    planner::plan(call, graph, &machine(limit), &request).unwrap()
}

fn ranking() -> Call {
    declared::RANKING.call([]).unwrap()
}

fn grouping() -> Call {
    declared::GROUPING.call([]).unwrap()
}

/// `text` with the figures of the edge-map framework, not the entry's, as `#`: the
/// partial values (one per reduction block), the readers' buffers (`cost::reader_bytes`:
/// the batch, the window of a stream) and what is summed from them: the step that reads,
/// the total of its stage, the peak when that stage is the peak, what a refusal needs and
/// the budgets of its ways forward, the window, what the page cache keeps and the
/// stage's reserve, which grows with its ledger. A figure in a column keeps the column: a
/// right-aligned figure ends where it ended, and what follows a left-aligned one starts
/// where it started. A way forward is its command and its note, two spaces apart: the
/// column of the notes follows the longest command, so `notes_aligned` checks it. The
/// rest is the entry's or the layout's.
fn masked(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let reader = lines
        .iter()
        .position(|l| l.trim_start().starts_with("read buffers"));
    let total = reader.map(|i| figure(lines[i], after(lines[i], "≤ ").unwrap()));
    let stage = reader.and_then(|i| {
        lines[..i]
            .iter()
            .rposition(|l| l.starts_with("    ") && !l.starts_with("     "))
    });
    let at_peak = stage.is_some_and(|i| lines[i].contains("at its peak"));
    let reserve = reader.and_then(|r| {
        (r..lines.len()).find(|&i| lines[i].trim_start().starts_with("outside the ledger"))
    });
    let ways = lines.iter().position(|l| l.trim() == "Ways forward:");
    let masked: Vec<String> = lines
        .iter()
        .enumerate()
        .map(|(i, &l)| {
            let mut l = l.to_owned();
            if Some(i) == reader {
                l = blank(&l, after(&l, "× ").unwrap(), Keep::Left);
                l = blank(&l, after(&l, "≤ ").unwrap(), Keep::Right);
            } else if l.trim_start().starts_with("partial values") {
                l = blank(&l, after(&l, "≤ ").unwrap(), Keep::Right);
            } else if Some(i) == stage || Some(i) == reserve {
                let at = l.rfind("  ").map(|b| l[..b + 2].chars().count()).unwrap();
                l = blank(&l, at, Keep::Right);
            } else if l.starts_with("  fits     peak ") && at_peak {
                l = blank(&l, after(&l, "peak ").unwrap(), Keep::Prose);
            } else if is_step(&l)
                && let Some(t) = &total
                && let Some(b) = l.find(&format!(" {t}"))
            {
                l = blank(&l, l[..=b].chars().count(), Keep::Right);
            }
            if ways.is_some_and(|w| i > w)
                && let Some((command, note)) = l.trim_start().split_once("  ")
            {
                l = format!("    {}  {}", typed(command), note.trim_start());
            }
            // The read window, on the line the `why` goes on to.
            if l.ends_with(" at a time") && l.starts_with("           ") {
                l = blank(&l, 11, Keep::Prose);
            }
            for anchor in [
                "needs ",
                "), and ",
                ") and ",
                "in passes, ",
                "keep the edges: ",
            ] {
                if let Some(at) = after(&l, anchor) {
                    l = blank(&l, at, Keep::Prose);
                }
            }
            l
        })
        .collect();
    masked.join("\n")
}

/// The command or call of a way forward with the budget it types as `#`.
fn typed(command: &str) -> String {
    ["--memory ", "memory=\""]
        .into_iter()
        .find_map(|a| after(command, a))
        .map_or(command.to_owned(), |at| blank(command, at, Keep::Prose))
}

/// Whether the notes of the ways forward of `text` start in one column: the layout
/// that `masked` leaves out.
fn notes_aligned(text: &str) -> bool {
    let Some((_, ways)) = text.split_once("Ways forward:\n") else {
        return false;
    };
    let starts: Vec<usize> = ways
        .lines()
        .map(|l| {
            let command = l.trim_start().split("  ").next().unwrap();
            let at = l.find(command).unwrap() + command.len();
            at + l[at..].len() - l[at..].trim_start().len()
        })
        .collect();
    starts.windows(2).all(|w| w[0] == w[1])
}

/// Where a figure shown as `#` keeps its place.
#[derive(Clone, Copy)]
enum Keep {
    /// Its last character, and a `≤` before it.
    Right,
    /// Where the text after the spaces that follow it starts.
    Left,
    /// No place: the line is prose.
    Prose,
}

/// The char index in `line` just after the first `anchor`.
fn after(line: &str, anchor: &str) -> Option<usize> {
    line.find(anchor)
        .map(|b| line[..b + anchor.len()].chars().count())
}

/// Whether `line` is a step of the plan: `  1  …`.
fn is_step(line: &str) -> bool {
    let c: Vec<char> = line.chars().take(5).collect();
    c.len() == 5 && c[..2] == [' ', ' '] && c[2].is_ascii_digit() && c[3..] == [' ', ' ']
}

/// The figure of `line` that starts at char `at`: a number and its unit, the unit after a
/// space or, in a typed budget, after no space.
fn figure(line: &str, at: usize) -> String {
    let chars: Vec<char> = line.chars().collect();
    chars[at..figure_end(&chars, at)].iter().collect()
}

fn figure_end(chars: &[char], at: usize) -> usize {
    const UNITS: [&str; 6] = ["bytes", "TB", "GB", "MB", "kB", "B"];
    let mut end = at;
    while end < chars.len()
        && (chars[end].is_ascii_digit() || chars[end] == ',' || chars[end] == '.')
    {
        end += 1;
    }
    if end == at {
        return at;
    }
    let rest: String = chars[end..].iter().collect();
    for skip in [" ", ""] {
        if let Some(r) = rest.strip_prefix(skip)
            && let Some(u) = UNITS.iter().find(|u| {
                r.strip_prefix(**u)
                    .is_some_and(|r| !r.starts_with(char::is_alphanumeric))
            })
        {
            return end + skip.len() + u.len();
        }
    }
    end
}

/// `line` with the figure that starts at char `at` as `#`, kept in its place as `keep`.
fn blank(line: &str, at: usize, keep: Keep) -> String {
    let chars: Vec<char> = line.chars().collect();
    let end = figure_end(&chars, at);
    if end == at {
        return line.to_owned();
    }
    let head: String = chars[..at].iter().collect();
    let tail: String = chars[end..].iter().collect();
    match keep {
        Keep::Prose => format!("{head}#{tail}"),
        Keep::Right => {
            let head = head.trim_end();
            let (head, mark) = match head.strip_suffix('≤') {
                Some(h) => (h.trim_end(), "≤ #"),
                None => (head, "#"),
            };
            let width = end - head.chars().count();
            format!("{head}{mark:>width$}{tail}")
        }
        Keep::Left => {
            let glued = tail.split(char::is_whitespace).next().unwrap_or("");
            let rest = tail[glued.len()..].trim_start();
            let gap = if rest.is_empty() {
                0
            } else {
                chars.len() - rest.chars().count() - at - 1 - glued.chars().count()
            };
            format!("{head}#{glued}{}{rest}", " ".repeat(gap))
        }
    }
}

/// The words of `text`, each figure (a number and its unit) as `#`, one space between
/// words: what holds whatever the figures are.
fn shape(text: &str) -> String {
    const UNITS: [&str; 6] = ["bytes", "TB", "GB", "MB", "kB", "B"];
    let mut out = String::new();
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if c.is_ascii_digit() {
            rest = rest.trim_start_matches(|c: char| c.is_ascii_digit() || c == ',' || c == '.');
            if let Some(unit) = UNITS.iter().find(|u| {
                rest.strip_prefix(' ')
                    .and_then(|r| r.strip_prefix(**u))
                    .is_some_and(|r| !r.starts_with(char::is_alphanumeric))
            }) {
                rest = &rest[1 + unit.len()..];
            }
            out.push('#');
        } else {
            out.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    out.lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect::<Vec<_>>()
        .join("\n")
}

/// § 1: in memory at the default budget. The `fits` line names where the budget came
/// from; the `plan` line gives the regime and its reason; the stages list their holders,
/// with the count behind a figure that is one count times a size, `≤` before a bound
/// with no known least, and the stage of the peak marked. A stage that only opens the
/// file is one line. `PageRank` reads alike.
#[test]
fn a_plan_in_memory_at_the_default_budget() {
    let p = plan_of(&ranking(), &orkut(), None, None);
    assert_eq!(
        masked(&text(&p, Surface::Python)),
        "\
Plan for ranking() on com-orkut.eg
  fits     peak # of 39.9 GB budget (default)
  plan     in memory — the graph fits the memory budget

  1  keep per-node state  memory  98.5 MB
  2  compute ranks        memory        #  at most 101 passes
  3  write the result     disk          —

  stages
    opening                                                     123 MB
    ranking, at its peak                                             #
      graph indexes                                            18.4 MB
      strengths                  3,072,441 × 8 bytes           24.6 MB
      ranks                      3,072,441 × 24 bytes          73.7 MB
      partial values                                               ≤ #
      read buffers               16 × #                            ≤ #
      page rounding                                           ≤ 131 kB
      outside the ledger         reserve                             #

  why      3,072,441 nodes × 32 bytes = 98.5 MB of state
           the edges (481 MB) fit the memory budget
  reads    mapped · in place, through the graph file's memory map
  threads  16 · reads: ranking read-ahead asked"
    );
    let pagerank = plan("pagerank", &orkut(), None, None);
    assert_eq!(
        shape(&text(&pagerank, Surface::Python)),
        shape(
            "\
Plan for pagerank() on com-orkut.eg
  fits     peak 172 MB of 39.9 GB budget (default)
  plan     in memory — the graph fits the memory budget

  1  keep per-node state              memory            98.9 MB
  2  compute ranks                    memory             3.4 MB   at most 101 passes
  3  write the result                 disk                    —

  stages
    opening                                                     123 MB
    pagerank, at its peak                                       172 MB
      graph indexes                                            18.4 MB
      strengths                  3,072,441 × 8 bytes           24.6 MB
      ranks                      3,072,441 × 24 bytes          73.7 MB
      node sets                                                 390 kB
      partial values                                         ≤ 45.0 kB
      read buffers               16 × 215 kB                  ≤ 3.4 MB
      page rounding                                           ≤ 152 kB
      outside the ledger         reserve                       51.6 MB

  why      3,072,441 nodes × 32 bytes = 98.9 MB of state
           the edges (481 MB) fit the memory budget
  reads    mapped · in place, through the graph file's memory map
  threads  16 · reads: pagerank read-ahead asked"
        )
    );
}

/// § 2: a plan that streams, in a container of 400 MB with a budget of 400 MB. The
/// readers' buffers show the threads behind them; the origin of the budget is spelled as
/// each interface takes it. `PageRank` reads alike.
#[test]
fn a_plan_that_streams_names_the_budget_as_each_interface_takes_it() {
    let p = plan_of(&ranking(), &orkut(), Some(400 * MB), Some(400 * MB));
    let python = text(&p, Surface::Python);
    assert_eq!(
        masked(&python),
        "\
Plan for ranking() on com-orkut.eg
  fits     peak # of 400 MB budget (memory=)
  plan     edges on disk, read in passes — the graph is 1.2× the memory budget

  1  keep per-node state  memory           98.5 MB
  2  compute ranks        edges from disk        #  at most 101 passes
  3  write the result     disk                   —

  stages
    opening                                                     121 MB
    ranking, at its peak                                             #
      graph indexes                                            18.4 MB
      strengths                  3,072,441 × 8 bytes           24.6 MB
      ranks                      3,072,441 × 24 bytes          73.7 MB
      partial values                                               ≤ #
      read buffers               16 × #                            ≤ #
      page rounding                                           ≤ 131 kB
      outside the ledger         reserve                             #

  why      3,072,441 nodes × 32 bytes = 98.5 MB of state
           the edges (481 MB) stay on disk and are read in passes,
           # at a time
  reads    direct · the page cache cannot keep the edges: # free
  threads  16 · reads: ranking read in order"
    );
    let command = python.replace(" budget (memory=)", " budget (--memory)");
    assert_eq!(text(&p, Surface::Command), command);
    let pagerank = plan("pagerank", &orkut(), Some(400 * MB), Some(400 * MB));
    assert_eq!(
        shape(&text(&pagerank, Surface::Python)),
        shape(
            "\
Plan for pagerank() on com-orkut.eg
  fits     peak 286 MB of 400 MB budget (memory=)
  plan     edges on disk, read in passes — the graph is 1.2× the memory budget

  1  keep per-node state              memory            98.9 MB
  2  compute ranks                    edges from disk    117 MB   at most 101 passes
  3  write the result                 disk                    —

  stages
    opening                                                     123 MB
    pagerank, at its peak                                       286 MB
      graph indexes                                            18.4 MB
      strengths                  3,072,441 × 8 bytes           24.6 MB
      ranks                      3,072,441 × 24 bytes          73.7 MB
      node sets                                                 390 kB
      partial values                                         ≤ 45.0 kB
      read buffers               16 × 7.3 MB                  ≤ 117 MB
      page rounding                                           ≤ 152 kB
      outside the ledger         reserve                       51.8 MB

  why      3,072,441 nodes × 32 bytes = 98.9 MB of state
           the edges (481 MB) stay on disk and are read in passes,
           7.0 MB at a time
  reads    direct · the page cache cannot keep the edges: 114 MB free
  threads  16 · reads: pagerank read in order"
        )
    );
}

/// § 10.18 (E25): on a machine whose page cache can keep the edges, a stream whose budget
/// does not hold the stream that reads through the page cache reads direct, and the
/// `reads` line says what the budget lacks of that stream, rounded up as a budget is. At
/// that stream's smallest budget the read is buffered, with its own reason.
#[test]
fn a_direct_read_that_the_budget_asks_for_says_what_the_budget_lacks() {
    let one = NonZeroUsize::MIN;
    let at = |memory, force| {
        let request = Request {
            memory: Some((memory, Origin::Argument)),
            threads: Some((one, Origin::Argument)),
            force,
            ..Request::default()
        };
        planner::plan(&call("pagerank"), &orkut(), &machine(None), &request).unwrap()
    };
    let through_cache = Force {
        regime: Some(planner::Regime::Streamed),
        read_mode: Some(everygraph_core::ReadMode::Buffered),
        ..Force::default()
    };
    let refused = at(1, through_cache);
    let shortfall = refused.refusal().unwrap().shortfall.as_ref().unwrap();
    let buffered = shortfall.smallest_budget_bytes.unwrap();
    let lines = |memory| {
        let text = text(&at(memory, Force::default()), Surface::Command);
        let from = text.find("  plan ").unwrap();
        let plan = text[from..].lines().next().unwrap().to_owned();
        let from = text.find("  reads ").unwrap();
        (plan, text[from..].to_owned())
    };
    let (plan, reads) = lines(buffered - 422_100);
    assert!(
        plan.starts_with("  plan     edges on disk, read in passes — "),
        "{plan}"
    );
    assert_eq!(
        reads,
        "  reads    direct · the budget lacks 423 kB to read through the page cache
  threads  1 · reads: pagerank read in order"
    );
    assert_eq!(
        lines(buffered).1,
        "  reads    buffered · the page cache can keep the edges: 39.9 GB free
  threads  1 · reads: pagerank read in order"
    );
}

/// § 3: a directed graph whose file does not hold its in-lists. The build is a stage of
/// its own, here the peak, and the kernel's stage holds the in-lists it built. `PageRank`
/// reads alike.
#[test]
fn a_plan_that_builds_the_in_lists_lists_both_stages() {
    let p = plan_of(&ranking(), &twitter(), None, None);
    assert_eq!(
        masked(&text(&p, Surface::Python)),
        "\
Plan for ranking() on twitter-2010.eg
  fits     peak 13.1 GB of 39.9 GB budget (default)
  plan     in memory — the graph fits the memory budget

  1  keep per-node state              memory  1.3 GB
  2  transpose the edges into memory  memory  6.6 GB  once, kept for later calls
  3  compute ranks                    memory       #  at most 101 passes
  4  write the result                 disk         —

  stages
    opening                                                     1.0 GB
    transposing, at its peak                                   13.1 GB
      graph indexes                                             250 MB
      edges turned around                                    ≤ 12.8 GB
      outside the ledger         reserve                        103 MB
    ranking                                                          #
      graph indexes                                             250 MB
      strengths                  41,652,230 × 8 bytes           333 MB
      ranks                      41,652,230 × 24 bytes          1.0 GB
      partial values                                               ≤ #
      read buffers               16 × #                            ≤ #
      edges turned around                                     ≤ 6.6 GB
      page rounding                                           ≤ 131 kB
      outside the ledger         reserve                             #

  why      41,652,230 nodes × 32 bytes = 1.3 GB of state
           the edges (5.8 GB) fit the memory budget
  reads    mapped · in place, through the graph file's memory map
  threads  16 · reads: transposing read-ahead asked, ranking read-ahead asked"
    );
    let pagerank = plan("pagerank", &twitter(), None, None);
    assert_eq!(
        shape(&text(&pagerank, Surface::Python)),
        shape(
            "\
Plan for pagerank() on twitter-2010.eg
  fits     peak 13.1 GB of 39.9 GB budget (default)
  plan     in memory — the graph fits the memory budget

  1  keep per-node state              memory             1.3 GB
  2  transpose the edges into memory  memory             6.6 GB   once, kept for later calls
  3  compute ranks                    memory             2.9 GB   at most 100 passes
  4  write the result                 disk                    —

  stages
    opening                                                     1.0 GB
    transposing, at its peak                                   13.1 GB
      graph indexes                                             250 MB
      edges turned around                                    ≤ 12.8 GB
      outside the ledger         reserve                        103 MB
    pagerank                                                   11.4 GB
      graph indexes                                             250 MB
      strengths                  41,652,230 × 8 bytes           333 MB
      ranks                      41,652,230 × 24 bytes          1.0 GB
      partial values                                          ≤ 203 kB
      read buffers               16 × 179 MB                  ≤ 2.9 GB
      edges turned around                                     ≤ 6.6 GB
      page rounding                                           ≤ 131 kB
      outside the ledger         reserve                       84.7 MB

  why      41,652,230 nodes × 32 bytes = 1.3 GB of state
           the edges (5.8 GB) fit the memory budget
  reads    mapped · in place, through the graph file's memory map
  threads  16 · reads: transposing read-ahead asked, pagerank read-ahead asked"
        )
    );
}

/// § 4: a refusal before any work. Its sentence says what the plan needs on the threads
/// it would take, so that a smaller smallest budget does not read as a contradiction. A
/// refused plan shows no regime. It offers the smallest budget on one thread and the
/// budget for all the threads, which round apart. `PageRank`'s refusal reads alike.
#[test]
fn a_refusal_says_the_threads_of_what_it_needs() {
    let p = plan_of(&ranking(), &orkut(), Some(400 * MB), Some(100 * MB));
    let r = refusal(&p);
    assert_eq!(r["message"], "Not enough memory for this step.");
    assert_eq!(
        masked(words(&r, "why")),
        "ranking needs # on 16 threads: 98.5 MB for per-node state (3,072,441 nodes × 32 \
         bytes), and # for buffers and the graph's indexes. The budget is 100 MB. The edges \
         stay on disk either way."
    );
    let python = masked(&text(&p, Surface::Python));
    let lines: Vec<&str> = python.lines().collect();
    assert_eq!(
        lines[1..3],
        ["  fits     no — needs #, the budget is 100 MB", ""]
    );
    assert!(
        python.ends_with(
            "  Ways forward:\n    g.ranking(memory=\"#\")  the smallest budget that works (1 \
             thread)\n    g.ranking(memory=\"#\")  the budget for all 16 threads"
        ),
        "{python}"
    );
    // On the command line the refusal that follows the plan gives the ways.
    let command = text(&p, Surface::Command);
    assert!(!command.contains("Ways forward"), "{command}");
    assert!(
        command.ends_with("reads: ranking default read-ahead"),
        "{command}"
    );
    let pagerank = plan("pagerank", &orkut(), Some(400 * MB), Some(100 * MB));
    let r = refusal(&pagerank);
    assert_eq!(r["message"], "Not enough memory for this step.");
    assert_eq!(
        shape(words(&r, "why")),
        shape(
            "pagerank needs 172 MB on 16 threads: 98.9 MB for per-node state (3,072,441 nodes \
             × 32 bytes), and 73.5 MB for buffers and the graph's indexes. The budget is 100 \
             MB. The edges stay on disk either way."
        )
    );
    let ways: Vec<(String, String)> = ways(&r)
        .into_iter()
        .map(|(command, note)| (shape(&command), note))
        .collect();
    let way = |note: &str| ("--memory #MB".to_owned(), note.to_owned());
    let lighter = (
        "--precision low".to_owned(),
        "32-bit state: about half the memory, slightly less exact".to_owned(),
    );
    assert_eq!(
        ways,
        [
            way("the smallest budget that works (1 thread)"),
            way("the budget for all 16 threads"),
            lighter
        ]
    );
}

/// § 4 and § 7: an entry whose tables are per thread has a budget for all the threads
/// well above the one-thread budget: the refusal offers both, as commands on the command
/// line and as calls in Python. Its state grows with the entries and the threads, so the
/// sentence names the two largest holders, with their counts. The error document keeps
/// its keys: the smallest budget is the one-thread figure, and each way has what it needs;
/// so it is for Leiden, whose sentence reads alike.
#[test]
fn a_refusal_offers_the_smallest_budget_and_the_one_for_all_threads() {
    let p = plan_of(&grouping(), &orkut(), None, Some(5 * GB));
    let r = refusal(&p);
    assert_eq!(
        masked(words(&r, "why")),
        "grouping needs # on 16 threads: 5.6 GB for the quotient graphs (234,370,166 × 24 \
         bytes), 3.2 GB for the group tables (16 × 200 MB) and # for the rest. The budget is \
         5.0 GB. The edges stay on disk either way."
    );
    assert!(!text(&p, Surface::Command).contains("Ways forward"));
    assert!(masked(&text(&p, Surface::Python)).ends_with(
        "  Ways forward:
    g.grouping(memory=\"#\")  the smallest budget that works (1 thread)
    g.grouping(memory=\"#\")  the budget for all 16 threads"
    ));
    assert!(notes_aligned(&text(&p, Surface::Python)));
    let communities = plan("communities", &orkut(), None, Some(6 * GB));
    assert_eq!(
        shape(words(&refusal(&communities), "why")),
        shape(
            "communities needs 10.1 GB on 16 threads: 5.7 GB for the quotient graphs, 3.5 GB \
             for the community tables (16 × 218 MB) and 892 MB for the rest. The budget is 6.0 \
             GB. The edges stay on disk either way."
        )
    );
    for (call, p) in [(grouping(), p), (call("communities"), communities)] {
        let one = Force {
            threads: Some(NonZeroUsize::MIN),
            ..Force::default()
        };
        // The plan that no budget fits on one thread is the one that needs least.
        let request = Request {
            memory: Some((1, Origin::Argument)),
            force: one,
            ..Request::default()
        };
        let least = planner::plan(&call, &orkut(), &machine(None), &request)
            .unwrap()
            .peak_bytes();
        let doc = refusal(&p);
        assert_eq!(doc["smallest_budget_bytes"], least);
        assert_eq!(doc["needs_bytes"], p.peak_bytes());
        let needs: Vec<&Value> = doc["ways_forward"]
            .as_array()
            .unwrap()
            .iter()
            .map(|w| &w["needs_bytes"])
            .collect();
        assert_eq!(needs, [&Value::from(least), &Value::from(p.peak_bytes())]);
    }
}

/// A way forward never names a budget this machine does not have: with 8 GB in all, the
/// budget for all 16 threads (10 GB) is left out, and the one-thread budget stays; so it
/// is for Leiden.
#[test]
fn a_refusal_leaves_out_a_budget_the_machine_does_not_have() {
    let ways = |p: Plan| ways(&refusal(&p));
    let p = plan_of(&grouping(), &orkut(), Some(8 * GB), Some(5 * GB));
    let masked_ways: Vec<(String, String)> = ways(p)
        .into_iter()
        .map(|(command, note)| (typed(&command), note))
        .collect();
    assert_eq!(
        masked_ways,
        [(
            "--memory #".to_owned(),
            "the smallest budget that works (1 thread)".to_owned()
        )]
    );
    let communities = ways(plan("communities", &orkut(), Some(8 * GB), Some(6 * GB)));
    let shapes: Vec<(String, &str)> = communities
        .iter()
        .map(|(command, note)| (shape(command), note.as_str()))
        .collect();
    assert_eq!(
        shapes,
        [(
            "--memory #GB".to_owned(),
            "the smallest budget that works (1 thread)"
        )]
    );
}

/// A Python way forward is a call that runs as it is written: a flag set against its
/// default is spelled, also when it is set to false. `communities --fast` is
/// `deterministic=False`, which needs less than the repeatable mode, so the way names it.
#[test]
fn a_way_forward_in_python_is_a_call_that_runs() {
    let graph = file("random.eg", (20_000, 320_000, 60), 700_000, false);
    let fast =
        everygraph_engine::call("communities", [("deterministic", Arg::Bool(false))]).unwrap();
    let at = |memory| {
        let request = Request {
            memory: Some((memory, Origin::Argument)),
            ..Request::default()
        };
        planner::plan(&fast, &graph, &machine(None), &request).unwrap()
    };
    let refused = refusal(&at(30 * MB));
    let ways = refused["ways_forward"].as_array().unwrap();
    assert!(!ways.is_empty());
    for w in ways {
        let (call, memory) = words(w, "python").split_once("memory=\"").unwrap();
        assert_eq!(call, "g.communities(deterministic=False, ", "{w:?}");
        let p = at(typed_bytes(memory.trim_end_matches("\")")));
        assert!(
            p.refusal().is_none(),
            "{w:?}: {}",
            text(&p, Surface::Command)
        );
    }
}

/// A refused plan's Python ways after a long call that leaves the note's first clause no
/// room: the note starts the next line at its column, 34, and goes on under itself, not
/// one word a line (E18; the call of a read with `out=` is the long one).
#[test]
fn a_way_after_a_long_call_wraps_its_note_in_words() {
    let p = plan_of(&ranking(), &orkut(), Some(400 * MB), Some(100 * MB));
    let mut doc = everygraph_host::document::plan(&p);
    let calls = [
        "eg.read(\"transfers.csv\", out=\"t.eg\", memory=\"250MB\", threads=1)",
        "eg.read(\"transfers-2024-full.csv\", out=\"transfers-full.eg\", memory=\"9GB\")",
    ];
    let ways = doc["refusal"]["ways_forward"].as_array_mut().unwrap();
    assert_eq!(ways.len(), calls.len());
    for (way, call) in ways.iter_mut().zip(calls) {
        way["python"] = call.into();
    }
    let shown = explain(&doc, Surface::Python, true, None);
    let (_, ways) = shown.split_once("  Ways forward:\n").unwrap();
    assert_eq!(
        ways,
        "    eg.read(\"transfers.csv\", out=\"t.eg\", memory=\"250MB\", threads=1)
                                  the smallest budget that works (1 thread)
    eg.read(\"transfers-2024-full.csv\", out=\"transfers-full.eg\", memory=\"9GB\")
                                  the budget for all 16 threads"
    );
}

/// The note on the figures of an experimental operation is there only where they are
/// upper bounds, as on Leiden (§ 7): not on triangles, whose figures hold an exact count
/// and a range (§ 5), nor on strong components, which hold pairs of no bound.
#[test]
fn only_figures_that_are_upper_bounds_say_so() {
    let strong = everygraph_engine::call("components", [("strong", Arg::Bool(true))]).unwrap();
    let request = Request::default();
    for p in [
        plan("triangles", &orkut(), None, None),
        planner::plan(&strong, &twitter(), &machine(None), &request).unwrap(),
    ] {
        let shown = text(&p, Surface::Command);
        assert!(shown.contains("\n  plan     "), "{shown}");
        assert!(!shown.contains("\n  note "), "{shown}");
    }
}

/// § 6: after a run, the lines of what it measured, under the same plan.
#[test]
fn a_plan_after_a_run_shows_what_was_measured() {
    let facts = RunFacts {
        passes: Some(21),
        wall_ns: Some(1_200_000_000),
        ..RunFacts::default()
    };
    let p = plan("pagerank", &orkut(), None, None);
    let before = text(&p, Surface::Python);
    let after = text(&p.clone().with_measured(Some(facts)), Surface::Python);
    assert_eq!(
        after,
        format!("{before}\n  measured 21 passes\n  elapsed  1 s")
    );
    // With the bytes it read, their rate and its processor time per GB.
    let timed = RunFacts {
        passes: Some(1),
        bytes_read: Some(GB),
        read_ns: Some(500_000_000),
        cpu_ns: Some(3_300_000_000),
        wall_ns: Some(101_000_000_000),
        ..RunFacts::default()
    };
    assert_eq!(
        text(&p.with_measured(Some(timed)), Surface::Python),
        format!(
            "{before}\n  measured 1 pass · 1.0 GB read at 2.0 GB/s · 3.3 core-s per GB\n           \
             core-s per GB: processor seconds for each GB read\n  elapsed  1 min 41 s"
        )
    );
}

/// § 7: an experimental operation whose entry declares each holder as an upper bound says
/// so with a note on its figures, and where its state grows with the entries or the
/// threads, the `why` line points to the holders. Leiden reads alike.
#[test]
fn an_experimental_operation_says_its_figures_are_upper_bounds() {
    let p = plan_of(&grouping(), &orkut(), None, None);
    assert_eq!(
        masked(&text(&p, Surface::Python)),
        "\
Plan for grouping() on com-orkut.eg
  fits     peak # of 39.9 GB budget (default)
  plan     in memory — the graph fits the memory budget
  note     experimental: these figures are upper bounds; a run holds far less

  1  keep per-node state  memory  9.1 GB
  2  find groups          memory       #  at most 24 passes
  3  write the result     disk         —

  stages
    opening                                                     123 MB
    grouping, at its peak                                            #
      graph indexes                                            18.4 MB
      levels                     3,072,441 × 36 bytes         ≤ 111 MB
      quotient graphs            234,370,166 × 24 bytes       ≤ 5.6 GB
      group tables               16 × 200 MB                  ≤ 3.2 GB
      partial values                                               ≤ #
      read buffers               32 × #                            ≤ #
      page rounding                                           ≤ 200 MB
      outside the ledger         reserve                             #

  why      9.1 GB of state, counted per holder above
           the edges (481 MB) fit the memory budget
  reads    mapped · in place, through the graph file's memory map
  threads  16 · reads: grouping read-ahead asked"
    );
    let communities = plan("communities", &orkut(), None, None);
    assert_eq!(
        shape(&text(&communities, Surface::Python)),
        shape(
            "\
Plan for communities() on com-orkut.eg
  fits     peak 10.1 GB of 39.9 GB budget (default)
  plan     in memory — the graph fits the memory budget
  note     experimental: these figures are upper bounds; a run holds far less

  1  keep per-node state              memory            10.0 GB
  2  find communities                 memory             6.9 MB   at most 24 passes

  stages
    opening                                                     123 MB
    communities, at its peak                                   10.1 GB
      graph indexes                                            18.4 MB
      strengths                  3,072,441 × 8 bytes         ≤ 24.6 MB
      levels                     3,072,441 × 36 bytes         ≤ 111 MB
      quotient graphs                                         ≤ 5.7 GB
      level state                                             ≤ 388 MB
      community tables           16 × 218 MB                  ≤ 3.5 GB
      partial values                                         ≤ 53.1 MB
      read buffers               32 × 215 kB                  ≤ 6.9 MB
      page rounding                                           ≤ 219 MB
      outside the ledger         reserve                       70.9 MB

  why      10.0 GB of state, counted per holder above
               the edges (481 MB) fit the memory budget
  reads    mapped · in place, through the graph file's memory map
  threads  16 · reads: communities read-ahead asked"
        )
    );
}

/// A run whose graph file cannot take its result says so in one line before the work, in
/// the plan block, in the text of `explain` and in the document, and keeps nothing: the
/// file cannot be written, or its disk has one byte less than the result needs. A run
/// served from the file, one without a file and one that never keeps its result have
/// nothing to say.
#[test]
fn a_result_that_its_file_cannot_take_is_said_in_the_plan() {
    let at = |free_bytes: Option<u64>| Machine {
        storage: Some(Storage {
            memory_backed: false,
            free_bytes,
        }),
        ..machine(None)
    };
    let beside = |call: &Call, graph: &GraphFacts, free: Option<u64>, output: u64| {
        let request = Request {
            output,
            ..Request::default()
        };
        let plan = planner::plan(call, graph, &at(free), &request).unwrap();
        let doc = everygraph_host::document::plan(&plan);
        let errors = everygraph_fixtures::schema::errors("plan:1", &doc);
        assert!(errors.is_empty(), "{errors:?}\n{doc}");
        (plan, doc)
    };
    let planned = |call: &Call, graph: &GraphFacts, free| beside(call, graph, Some(free), 0);
    let graph = orkut();
    let read_only = GraphFacts {
        read_only: true,
        ..orkut()
    };
    let (kept, doc) = planned(&ranking(), &graph, 500 * GB);
    assert!(kept.stored());
    assert_eq!(doc["output"]["path"], "graphs/com-orkut.eg");
    assert!(doc["output"].get("unkept").is_none(), "{doc}");
    let short = planned(&ranking(), &graph, 0).1;
    let needs = short["output"]["unkept"]["needs_bytes"].as_u64().unwrap();
    assert!(planned(&ranking(), &graph, needs).0.stored());

    // An output on the same disk goes first; one that does not fit there takes nothing.
    // A disk that does not say its size leaves nothing out.
    let output = 1_000_000;
    let both = beside(&ranking(), &graph, Some(needs + output), output);
    assert!(both.0.stored());
    let (plan, doc) = beside(&ranking(), &graph, Some(needs + output - 1), output);
    assert!(plan.fits() && !plan.stored());
    assert_eq!(doc["output"]["unkept"]["available_bytes"], needs - 1);
    assert_eq!(doc["output"]["free_bytes"], needs + output - 1);
    assert!(
        beside(&ranking(), &graph, Some(needs), needs + 1)
            .0
            .stored()
    );
    let (plan, doc) = beside(&ranking(), &graph, None, output);
    assert!(plan.stored());
    let unknown = Some(&serde_json::Value::Null);
    let free = [&doc["output"], &doc["scratch"]].map(|place| place.get("free_bytes"));
    assert_eq!(free, [unknown; 2]);
    let event = Event::Plan {
        document: &doc,
        long: true,
    };
    let block = render(&[event], Surface::Command, Style::PLAIN, 80);
    assert!(!block.contains("free on disk"), "{block}");

    let room = "it needs 25 MB, and 800 kB are free";
    let exact = "it needs 24.61230 MB, and 24.61229 MB are free";
    let write = "the file cannot be written";
    for (graph, free, code, why) in [
        (&graph, 800_000, "no_room", room),
        (&graph, needs - 1, "no_room", exact),
        (&read_only, 500 * GB, "read_only", write),
        (&read_only, 800_000, "read_only", write),
    ] {
        let (plan, doc) = planned(&ranking(), graph, free);
        assert!(plan.fits() && !plan.stored(), "{why}");
        let said = format!("The result will not be kept in com-orkut.eg: {why}.");
        let mut unkept = serde_json::json!({"code": code, "reason": said, "needs_bytes": needs});
        if code == "no_room" {
            unkept["available_bytes"] = free.into();
        }
        assert_eq!(
            doc["output"],
            serde_json::json!({
                "path": null,
                "kind": "none",
                "free_bytes": free,
                "unkept": unkept,
            })
        );
        assert_eq!(doc["estimate"]["output_bytes"]["value"], 0);
        let steps = doc["steps"].as_array().unwrap();
        assert!(steps.iter().all(|s| s["where"] != "disk"), "{steps:?}");
        let plan_text = text(&plan, Surface::Command);
        let note: String = plan_text.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(note.contains(&format!("note {said}")), "{plan_text}");
        let block = render(
            &[Event::Plan {
                document: &doc,
                long: true,
            }],
            Surface::Command,
            Style::PLAIN,
            80,
        );
        assert!(block.contains("result 25 MB, not kept\n"), "{block}");
    }

    let served = GraphFacts {
        kept: true,
        ..read_only.clone()
    };
    let unwritten = GraphFacts {
        path: None,
        in_memory: true,
        stored: None,
        ..read_only.clone()
    };
    for (call, graph) in [
        (&ranking(), &served),
        (&ranking(), &unwritten),
        (&call("communities"), &read_only),
    ] {
        let (plan, doc) = planned(call, graph, 0);
        assert!(!plan.stored() && plan.unkept().is_none());
        assert!(doc["output"].get("unkept").is_none(), "{doc}");
    }
}

/// A machine of 16 cores whose memory is not known, so that no budget is above it.
fn unknown_memory() -> Machine {
    Machine {
        memory: None,
        storage: Some(Storage {
            memory_backed: false,
            free_bytes: Some(1 << 40),
        }),
        pages: Rounding::NONE,
        ..machine(None)
    }
}

/// A call on `threads` threads within the budget `memory` given by the caller.
fn given(memory: u64, threads: usize) -> Request {
    Request {
        memory: Some((memory, Origin::Argument)),
        force: Force {
            threads: NonZeroUsize::new(threads),
            ..Force::default()
        },
        ..Request::default()
    }
}

/// `text` with each figure, a number and its unit, as `#`.
fn hidden(text: &str) -> String {
    const UNITS: [&str; 5] = ["TB", "GB", "MB", "kB", "B"];
    let mut out = String::new();
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if c.is_ascii_digit() {
            rest = rest.trim_start_matches(|c: char| c.is_ascii_digit() || c == ',' || c == '.');
            let unit = [" ", ""].into_iter().find_map(|gap| {
                let r = rest.strip_prefix(gap)?;
                let u = UNITS.iter().find(|u| {
                    r.strip_prefix(**u)
                        .is_some_and(|r| !r.starts_with(char::is_alphanumeric))
                })?;
                Some(gap.len() + u.len())
            });
            rest = &rest[unit.unwrap_or(0)..];
            out.push('#');
        } else {
            out.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    out
}

/// The `why` lines that say where the budget and the edges come from: a budget below the
/// memory free leaves the page cache the edges, beside the budget, and the default budget
/// of a system that reports no memory figure is the smallest that fits (P-11).
#[test]
fn the_why_lines_say_what_holds_the_edges_and_why_the_budget() {
    let lines = |p: &Plan| -> Vec<String> {
        text(p, Surface::Command)
            .lines()
            .skip_while(|l| !l.starts_with("  why"))
            .take_while(|l| !l.starts_with("  reads"))
            .map(str::to_owned)
            .collect()
    };
    let cached = plan_of(&ranking(), &orkut(), None, Some(400 * MB));
    assert_eq!(
        lines(&cached)[1],
        "           the edges (481 MB) are read from the page cache, beside the budget"
    );
    // Past 80 columns, the line goes on under its value (E16).
    let smallest = [
        "           the budget is the smallest that fits: the system reports no memory",
        "           figure",
    ];
    assert!(!lines(&cached).iter().any(|l| l == smallest[0]));
    let default = planner::plan(&ranking(), &orkut(), &unknown_memory(), &Request::default());
    let default = default.unwrap();
    let why = lines(&default);
    assert_eq!(why.len(), 4, "{why:?}");
    assert!(why[1].contains("stay on disk"), "{why:?}");
    assert_eq!(why[2..], smallest);
}

/// The step table of a plan that fits and of one refused, whole, on a graph of 7 nodes
/// in a container of 32 GB.
#[test]
fn the_text_of_a_plan_and_of_a_refusal_whole() {
    let graph = GraphFacts {
        path: Some("graphs/test.eg".into()),
        bytes: 20,
        nodes: 7,
        edges: 14,
        entries: 14,
        data_bytes: 20,
        max_degree: 3,
        directed: false,
        repeats: false,
        kept: false,
        held: 136,
        opened: 0,
        inn: None,
        in_size: None,
        union_growth: 0,
        hints: Hints::default(),
        in_memory: false,
        read_only: false,
        table_bytes: 0,
        stored: Some(planner::Stored {
            cached: Some(0),
            direct: Ok(()),
        }),
    };
    let m = Machine {
        memory: Some(SystemMemory::new(64 * GB, 16 * GB, Some(32 * GB), None)),
        storage: Some(Storage {
            memory_backed: false,
            free_bytes: Some(1 << 40),
        }),
        pages: Rounding::NONE,
        ..machine(None)
    };
    let plan = |op: Call, budget| planner::plan(&op, &graph, &m, &given(budget, 1)).unwrap();
    let (fits, refused) = (
        plan(declared::RANKING.call([]).unwrap(), 1 << 30),
        plan(declared::JOINING.call([]).unwrap(), 100),
    );
    assert_eq!(
        text(&fits, Surface::Command),
        "\
Plan for ranking() on test.eg
  fits     peak 18.9 MB of 1.1 GB budget (--memory)
  plan     in memory — the graph fits the memory budget

  1  keep per-node state  memory   240 B
  2  compute ranks        memory  7.3 kB  at most 101 passes
  3  write the result     disk         —

  stages
    ranking, at its peak                                       18.9 MB
      graph indexes                                              136 B
      strengths                  7 × 8 bytes                      56 B
      ranks                      7 × 24 bytes                    168 B
      partial values                                            ≤ 16 B
      read buffers               1 × 7.3 kB                   ≤ 7.3 kB
      outside the ledger         reserve                       18.9 MB

  why      7 nodes × 34 bytes = 240 B of state
           the edges (20 B) fit the memory budget
  reads    mapped · in place, through the graph file's memory map
  threads  1, forced · reads: ranking read-ahead asked"
    );
    assert_eq!(
        text(&refused, Surface::Command),
        "\
Plan for joining() on test.eg
  fits     no — needs 18.9 MB, the budget is 100 B

  1  keep per-node state  memory            124 B
  2  join labels          edges from disk  7.3 kB  1 pass
  3  write the result     disk                  —

  stages
    joining, at its peak                                       18.9 MB
      graph indexes                                              136 B
      labels and roots                                           108 B
      partial values                                            ≤ 16 B
      read buffers               1 × 7.3 kB                   ≤ 7.3 kB
      outside the ledger         reserve                       18.9 MB

  why      7 nodes × 17 bytes = 124 B of state
           the edges (20 B) stay on disk and are read as needed
  reads    mapped · in place, through the graph file's memory map
  threads  1, forced · reads: joining default read-ahead"
    );
}

/// The text of a plan decided after counting (`design/preview/explain.md` § 5): two
/// `fits` lines, with what counting holds and what it counts, then the most after; the
/// holder counted first with its range, on a line of its own under a long name, and the
/// stage with the range of the two, aligned alike in ASCII.
#[test]
fn a_plan_decided_after_counting_says_what_it_counts() {
    let op = declared::counting::COUNTING.call([]).unwrap();
    let (nodes, entries) = (1_u64 << 20, 1_u64 << 24);
    let data_bytes = 2 * entries + nodes;
    let g = GraphFacts {
        path: Some("graphs/counts.eg".into()),
        bytes: 2 * data_bytes + nodes,
        nodes: 1 << 20,
        edges: entries,
        entries,
        data_bytes,
        max_degree: 1000,
        directed: false,
        repeats: false,
        kept: false,
        held: nodes,
        opened: 0,
        inn: None,
        in_size: None,
        union_growth: 0,
        hints: Hints::default(),
        in_memory: true,
        read_only: false,
        table_bytes: 0,
        stored: None,
    };
    let m = unknown_memory();
    let plenty = planner::plan(&op, &g, &m, &given(1 << 40, 1)).unwrap();
    let budget = plenty.counting_bytes().midpoint(plenty.peak_bytes());
    let p = planner::plan(&op, &g, &m, &given(budget, 1)).unwrap();
    assert_eq!(p.band(), planner::Band::Checkpoint);
    let shown = text(&p, Surface::Python);
    let lines: Vec<&str> = shown.lines().collect();
    // What counting holds, the budget between it and the most, and the most hold the
    // readers' buffers, the kernels' figure: they are `#`.
    assert_eq!(
        lines[1..3].iter().map(|l| hidden(l)).collect::<Vec<_>>(),
        [
            "  fits     # of # budget (memory=) to count the kept lists,",
            "           then up to #: decided once they are counted",
        ],
        "{shown}"
    );
    let (header, stages) = shown
        .split_once("  stages\n")
        .unwrap()
        .1
        .split_once('\n')
        .unwrap();
    assert_eq!(
        hidden(header),
        "    counting, at its peak                             # … #"
    );
    assert!(
        stages.starts_with(
            "      graph indexes                                             1.0 MB
      counts                     1,048,576 × 8 bytes            8.4 MB
      kept entries, 8 bytes each and a node
                                 counted first         8.4 MB … 143 MB
      spare                      1,048,576 × 64 bytes        ≤ 67.1 MB
"
        ),
        "{shown}"
    );
    // In ASCII, `<=` and `...` take the room of the padding: each figure ends where it
    // does in Unicode.
    let doc = everygraph_host::document::plan(&p);
    let ascii = explain(&doc, Surface::Python, false, None);
    assert_eq!(ascii.lines().count(), lines.len());
    for (a, u) in ascii.lines().zip(&lines) {
        let swapped = u.replace('≤', "<=").replace('…', "...");
        let words = |t: &str| t.split_whitespace().collect::<Vec<_>>().join(" ");
        assert_eq!(a.chars().count(), u.chars().count(), "{a}");
        assert_eq!(words(a), words(&swapped), "{a}");
    }
    // The run counts more than the budget holds: refused there, with what it counted in
    // words (E10), and one budget on the thread it runs on.
    let counted = Counted {
        holders: &[(declared::counting::KEPT, 8 << 24)],
        lists: ListCounts {
            nodes: 1_134_890,
            entries: 2_987_624,
        },
    };
    let refused = refusal(&p.counted(counted));
    assert_eq!(refused["message"], "Not enough memory to go on.");
    let (counts, needs) = words(&refused, "why").split_once('\n').unwrap();
    assert_eq!(
        counts,
        "The kept lists of 1,134,890 nodes hold 2,987,624 entries:"
    );
    assert_eq!(
        hidden(needs),
        "counting needs #, now counted exactly. The budget is #."
    );
    let python = message::refused(
        Surface::Python,
        &message::Refused {
            document: &refused,
            held_elsewhere: None,
            operation: "counting",
            graph: "g.eg",
        },
    );
    let (counts, needs) = python.headline.split_once(", so it").unwrap();
    assert_eq!(
        counts,
        "counting() cannot go on: the kept lists of 1,134,890 nodes hold 2,987,624 entries"
    );
    assert_eq!(
        hidden(needs),
        " needs #, now counted exactly; the budget is #."
    );
    // One node holding one entry is said in the singular.
    let one = refusal(&p.counted(Counted {
        lists: ListCounts {
            nodes: 1,
            entries: 1,
        },
        ..counted
    }));
    assert!(words(&one, "why").starts_with("The kept lists of 1 node hold 1 entry:\n"));
    let ways: Vec<(String, String)> = ways(&refused)
        .into_iter()
        .map(|(command, note)| (hidden(&command), note))
        .collect();
    assert_eq!(
        ways,
        [(
            "--memory #".to_owned(),
            "the smallest budget that works for this graph".to_owned()
        )]
    );
}

/// The host words the engine's plan document and changes none of its data: a real
/// parameter and the regime's ratio come back as the engine wrote them, byte for byte
/// (`serde_json` reads a float exactly only with `float_roundtrip`).
#[test]
fn the_host_keeps_the_engines_figures_byte_for_byte() {
    let damping = 0.002_236_466_666_666_666_6;
    let call = everygraph_engine::call("pagerank", [("damping", Arg::Real(damping))]).unwrap();
    for budget in (0..60).map(|i| 30 * MB + i * 17 * MB) {
        let p = plan_of(&call, &orkut(), None, Some(budget));
        let mut doc = everygraph_host::document::plan(&p);
        let regime = doc["regime"].as_object_mut().unwrap();
        regime.shift_remove("reason");
        regime.shift_remove("read_mode_reason");
        for step in doc["steps"].as_array_mut().unwrap() {
            step.as_object_mut().unwrap().shift_remove("work");
        }
        if doc["refusal"].is_object() {
            continue;
        }
        assert_eq!(doc.to_string(), p.to_json(), "at a budget of {budget} B");
    }
}

/// The `explain` of a plan document `doc`, in Python, with the budget of the origin
/// `graph` given in `given_in`.
fn shown(doc: &Value, given_in: Option<&str>) -> String {
    explain(doc, Surface::Python, true, given_in)
}

/// The forms of `design/preview/explain.md` § 10 that the host draws, each as the preview
/// draws it. E8: the budget's origin names where to change it. E12: `forced` in place of
/// the reason on each line a forced choice changes. E14: only the parameters set away
/// from their defaults, a node as the caller typed it, and past 80 columns a break after a
/// comma. E15: columns as wide as the plan needs, a long row's work on the next line. E16:
/// a long `plan` line broken at its clause. E19: a long `threads` line broken after a
/// comma, under the first phase. E20: the count a kept result gives. And no line passes
/// 80 columns.
#[test]
fn the_forms_of_section_10() {
    let at = |origin| {
        let request = Request {
            memory: Some((400 * MB, origin)),
            ..Request::default()
        };
        let p = planner::plan(&ranking(), &orkut(), &machine(None), &request).unwrap();
        everygraph_host::document::plan(&p)
    };
    let fits = |doc: &Value, given_in| hidden(shown(doc, given_in).lines().nth(1).unwrap());
    let environment = at(Origin::Environment);
    assert_eq!(
        fits(&environment, None),
        "  fits     peak # of # budget (EVERYGRAPH_MEMORY)"
    );
    let graph = at(Origin::Graph);
    assert_eq!(
        fits(&graph, Some("eg.open")),
        "  fits     peak # of # budget (eg.open)"
    );
    assert_eq!(
        fits(&graph, Some("eg.read")),
        "  fits     peak # of # budget (eg.read)"
    );
    assert_eq!(
        hidden(&explain(&environment, Surface::Command, true, None))
            .lines()
            .nth(1),
        Some("  fits     peak # of # budget (EVERYGRAPH_MEMORY)")
    );

    let forced = Request {
        force: Force {
            regime: Some(planner::Regime::Streamed),
            threads: NonZeroUsize::new(4),
            ..Force::default()
        },
        ..Request::default()
    };
    let p = planner::plan(&ranking(), &orkut(), &machine(None), &forced).unwrap();
    let doc = everygraph_host::document::plan(&p);
    assert_eq!(doc["forced"], serde_json::json!(["regime", "threads"]));
    let forced_text = shown(&doc, None);
    let line = |label: &str| {
        let found = forced_text.lines().find(|l| l.starts_with(label));
        found.unwrap().to_owned()
    };
    assert_eq!(
        line("  plan "),
        "  plan     edges on disk, read in passes — forced"
    );
    assert_eq!(
        line("  threads "),
        "  threads  4, forced · reads: ranking read in order"
    );

    let damped = declared::RANKING
        .call([("damping", Arg::Real(0.9))])
        .unwrap();
    let headline = |call: &Call, graph: &GraphFacts| {
        let p = planner::plan(call, graph, &machine(None), &Request::default()).unwrap();
        let text = text(&p, Surface::Python);
        text.lines()
            .take_while(|l| !l.starts_with("  fits"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(
        headline(&damped, &orkut()),
        "Plan for ranking() on com-orkut.eg — damping 0.9"
    );
    let mut named = orkut();
    named.path = Some("graphs/com-orkut-with-a-name-long-enough-to-pass-the-width.eg".into());
    let both = declared::RANKING
        .call([("damping", Arg::Real(0.9)), ("max_iter", Arg::Count(50))])
        .unwrap();
    assert_eq!(
        headline(&both, &named),
        "Plan for ranking() on com-orkut-with-a-name-long-enough-to-pass-the-width.eg —\n  \
         damping 0.9, max_iter 50"
    );
    let source = everygraph_engine::call("bfs", vec![("source", Arg::Node(0))]).unwrap();
    let p = planner::plan(&source, &orkut(), &machine(None), &Request::default()).unwrap();
    let mut doc = everygraph_host::document::plan(&p);
    everygraph_host::document::typed(&mut doc, [("source", serde_json::json!("Q42"))]);
    assert!(shown(&doc, None).starts_with("Plan for bfs() on com-orkut.eg — source Q42\n"));
    assert_eq!(doc["parameters"]["source"], "Q42");

    // The rows of § 10.8, the work of the second on the line under it.
    let mut doc = everygraph_host::document::plan(&p);
    doc["steps"] = serde_json::json!([
        {"step": "keep per-node state", "where": "memory", "memory_bytes": 1_600_000, "work": null},
        {"step": "merge both directions into memory", "where": "memory", "memory_bytes": 2_800_000,
         "work": "once, kept for later calls"},
        {"step": "peel cores", "where": "memory", "memory_bytes": 1_200_000, "work": "2 passes"},
        {"step": "write the result", "where": "disk", "memory_bytes": null, "work": null},
    ]);
    // The reason of § 10.9 and three phases of § 10.12.
    doc["regime"]["name"] = "streamed".into();
    doc["regime"]["reason"] =
        "the graph is 0.1× the memory budget, and the state leaves 1.9 MB of it".into();
    doc["budget"]["threads"] = 16.into();
    doc["phases"] = serde_json::json!([
        {"name": "transposing", "advice": "sequential"},
        {"name": "merging", "advice": "sequential"},
        {"name": "kcore", "advice": "will_need"},
    ]);
    let long = shown(&doc, None);
    assert!(
        long.contains(
            "  plan     edges on disk, read in passes — the graph is 0.1× the memory budget,
           and the state leaves 1.9 MB of it
"
        ),
        "{long}"
    );
    assert!(
        long.contains(
            "
  1  keep per-node state                memory  1.6 MB
  2  merge both directions into memory  memory  2.8 MB
     once, kept for later calls
  3  peel cores                         memory  1.2 MB  2 passes
  4  write the result                   disk         —
"
        ),
        "{long}"
    );
    assert!(
        long.ends_with(
            "  threads  16 · reads: transposing read in order, merging read in order,
                       kcore read-ahead asked"
        ),
        "{long}"
    );
    assert!(long.lines().all(|l| l.chars().count() <= 80), "{long}");

    // § 10.13: the nodes of the largest component, from a kept `components()`.
    let mut road = file("roadnet-ca.eg", (1_965_206, 11_066_428, 12), 9 * MB, false);
    road.hints.largest_component = Some(everygraph_engine::hints::Hint {
        value: 1_957_027,
        from: "results/components/00112233445566778899aabbccddeeff".into(),
    });
    let p = planner::plan(&ranking(), &road, &machine(None), &Request::default()).unwrap();
    let road_text = text(&p, Surface::Python);
    let known: Vec<&str> = road_text
        .lines()
        .filter(|l| l.starts_with("  known"))
        .collect();
    assert_eq!(
        known,
        ["  known    largest component 1,957,027 nodes (99.58%), from components()"]
    );
    let p = planner::plan(&ranking(), &orkut(), &machine(None), &Request::default()).unwrap();
    assert!(!text(&p, Surface::Python).contains("known"));
}

/// An operation whose state has no bound, as an experimental entry may declare; it is
/// only planned here.
mod loose {
    use everygraph_core::Memory;
    use everygraph_kernels::edge_map::{Error, Source};
    use everygraph_kernels::operation::{
        Args, Bytes, Category, ColumnSpec, Entry, Holder, Kernel, KernelInput, Output, Pass,
        ResultColumnType, Returns, Schema, Times, Work,
    };

    pub(super) static LOOSE: Entry = Entry::new(
        "loose",
        Category::Structure,
        "state of no bound",
        Returns::Fixed(Schema::nodes(&[ColumnSpec::new(
            "loose",
            ResultColumnType::U32,
            "a toy",
        )])),
        |_, _| {
            Work::one(
                "search",
                vec![
                    Holder::exact("per-node state", Bytes::nodes(24), &[]),
                    Holder::unknown("anything", &[]),
                ],
                1,
                vec![Pass::mixed("rounds", Times::Open("rounds that double"))],
            )
        },
        &Loose,
    );

    struct Loose;

    impl Kernel for Loose {
        fn run<S: Source>(
            &self,
            _: &Args,
            _: &KernelInput<'_, '_, '_, S>,
            _: &Memory,
        ) -> Result<Output, Error> {
            Err(Error::Invalid("only planned"))
        }
    }
}

/// § 10.2: a plan without a bound shows its stages: its holder says `no bound` and its
/// stage `at least`, and the `fits` line names the budget's origin.
#[test]
fn a_plan_without_a_bound_shows_its_stages() {
    let call = loose::LOOSE.call([]).unwrap();
    let epinions = file(
        "soc-epinions1.eg",
        (75_879, 508_837, 3_044),
        1_800_000,
        true,
    );
    let p = planner::plan(&call, &epinions, &machine(None), &Request::default()).unwrap();
    let text = text(&p, Surface::Python);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0], "Plan for loose() on soc-epinions1.eg", "{text}");
    assert_eq!(
        hidden(lines[1]),
        "  fits     peak at least # of # budget (default): no bound"
    );
    let stage = lines.iter().find(|l| l.contains("at its peak")).unwrap();
    assert!(hidden(stage).ends_with("at least #"), "{text}");
    let unbounded = lines
        .iter()
        .find(|l| l.ends_with("no bound") && l.starts_with("      "));
    assert!(unbounded.is_some(), "{text}");
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("  why      75,879 nodes × ")),
        "{text}"
    );
}
