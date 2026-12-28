// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The columns the build stores (`docs/spec/eg-columns.md` § 6) against an oracle that
//! groups the input rows by pair itself: on every graph of the CI corpus, under every
//! option, in memory and with spills. And the same bytes at 1, 4 and 16 threads.

use crate::support;

use std::collections::BTreeMap;
use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use everygraph_core::{
    Budget, ByteSink, ByteSource, InsufficientBudget, Memory, MemorySource, widen,
};
use everygraph_format::columns::{ColumnLayout, ColumnReader, ColumnStats, SectionNames};
use everygraph_format::container::{Container, Provenance, Writer};
use everygraph_format::verify::{Depth, verify};
use everygraph_oracle::corpus::{Tier, specs};
use everygraph_oracle::generators::generate;
use everygraph_oracle::rng::SplitMix64;

use everygraph_ingest::build::*;
use everygraph_ingest::hooks::{
    BUILD_TUNING, BuildTuning, add_tuned, build_tuned, open_with_chunk,
};
use everygraph_ingest::ids::MemoryScratch;
use everygraph_ingest::text::{Delimiter, TextOptions};
use support::build::{FailingSink, SMALL, SPILLING, all_options, read_back};

/// One input row: its ends, its weight and its time in seconds.
#[derive(Clone, Copy, Debug)]
struct Row {
    u: u32,
    v: u32,
    w: f64,
    t: i64,
}

/// The rows of a corpus graph with weights that are multiples of 1/16, some negative
/// and some −0.0, and times from a small range (so that many events tie on time and are
/// ordered by input position). One pair also gets the rows 10^16, 1 and −10^16, first,
/// in the middle and last: their exact sum is 1, a sum in `f64` in any order 0 or 2.
fn rows_of(src: &[u32], dst: &[u32], seed: u64) -> Vec<Row> {
    let mut rng = SplitMix64::new(seed);
    let mut rows: Vec<Row> = src
        .iter()
        .zip(dst)
        .map(|(&u, &v)| {
            let w = match rng.below(10) {
                0 => -0.0,
                1 => -f64::from(rng.below_u32(64)) / 16.0,
                _ => f64::from(rng.below_u32(64)) / 16.0,
            };
            let t = i64::try_from(rng.below(6)).unwrap();
            Row { u, v, w, t }
        })
        .collect();
    if let Some((&u, &v)) = src.iter().zip(dst).find(|(u, v)| u != v) {
        let row = |w| Row { u, v, w, t: 0 };
        rows.insert(0, row(1e16));
        rows.insert(rows.len() / 2, row(1.0));
        rows.push(row(-1e16));
    }
    rows
}

/// The exact sum of weights that are multiples of 1/16 below 2^59, rounded once: added
/// as integers.
fn exact_sum(weights: impl Iterator<Item = f64>) -> f64 {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "integers below 2^63, exact"
    )]
    let sixteenths: i128 = weights.map(|w| (w * 16.0) as i128).sum();
    #[expect(clippy::cast_precision_loss, reason = "the one rounding")]
    let sum = sixteenths as f64 / 16.0;
    sum
}

/// The rows as text; a header when there is none.
fn text(rows: &[Row]) -> Vec<u8> {
    let mut out = String::new();
    if rows.is_empty() {
        out += "from\tto\tcolumn 3\tcolumn 4\n";
    }
    for r in rows {
        out += &format!("{}\t{}\t{:?}\t{}\n", r.u, r.v, r.w, r.t);
    }
    out.into_bytes()
}

/// Which columns are read, and how the build runs.
#[derive(Clone, Copy)]
struct Case<'t> {
    graph: GraphOptions,
    weight: bool,
    time: bool,
    budget: u64,
    tuning: &'t BuildTuning,
    in_adjacency: bool,
    threads: usize,
}

fn build_bytes(case: &Case<'_>, text: &[u8]) -> Result<(Vec<u8>, Report), BuildError> {
    let (sink, report) = build_into(case, text, MemorySource::new(Vec::new()))?;
    Ok((sink.into_inner(), report))
}

fn build_into<K: ByteSink + Send + Sync>(
    case: &Case<'_>,
    text: &[u8],
    sink: K,
) -> Result<(K, Report), BuildError> {
    build_chunked(case, text, sink, 96)
}

/// [`build_into`] with text blocks of `chunk` bytes.
fn build_chunked<K: ByteSink + Send + Sync>(
    case: &Case<'_>,
    text: &[u8],
    sink: K,
    chunk: usize,
) -> Result<(K, Report), BuildError> {
    let options = TextOptions {
        delimiter: Delimiter::Byte(b'\t'),
        weight: case.weight.then(|| "3".to_owned()),
        time: case.time.then(|| "4".to_owned()),
        ..TextOptions::default()
    };
    let reader = open_with_chunk(MemorySource::new(text), &options, chunk).unwrap();
    let memory = Memory::from(Arc::new(Budget::new(case.budget)));
    let mut options = BuildOptions::new(case.graph, NonZeroUsize::new(case.threads).unwrap());
    options.in_adjacency = case.in_adjacency;
    let unfinished = build_tuned(
        &reader,
        &options,
        &memory,
        &MemoryScratch,
        sink,
        &Silent,
        case.tuning,
    )?;
    unfinished.commit(Provenance::default())
}

/// A column read back: its values as `u64` bits, and its statistics.
fn column(
    file: &Container<MemorySource<&[u8]>>,
    scope: &str,
    name: &str,
) -> (Vec<u64>, ColumnStats) {
    let names = SectionNames::new(scope, name);
    let bytes = |n: &str| file.section(n).unwrap().as_slice().unwrap().to_vec();
    let layout = ColumnLayout::parse(&bytes(&names.layout)).unwrap();
    let stats = ColumnStats::parse(&bytes(&names.stats), &layout).unwrap();
    let column = ColumnReader::open(&layout, file.section(&names.column).unwrap()).unwrap();
    let mut values = Vec::new();
    let mut left = layout.rows();
    for batch in layout.batches() {
        let rows = left.min(layout.batch_rows());
        left -= rows;
        let mut raw = vec![0; usize::try_from(rows * 8).unwrap()];
        column
            .source()
            .read_at(batch.values.start, &mut raw)
            .unwrap();
        values.extend(
            raw.chunks_exact(8)
                .map(|b| u64::from_le_bytes(b.try_into().unwrap())),
        );
    }
    (values, stats)
}

fn f(bits: u64) -> f64 {
    f64::from_bits(bits)
}

fn t(bits: u64) -> i64 {
    i64::from_le_bytes(bits.to_le_bytes())
}

/// The bits a float is stored as: −0.0 as +0.0 (`docs/spec/eg-columns.md` § 1).
fn stored(x: f64) -> u64 {
    if x == 0.0 { 0 } else { x.to_bits() }
}

/// The statistics of `values` computed here: sums of multiples of 1/16 and of small
/// integers are exact in any order.
fn check_stats(stats: &ColumnStats, values: &[u64], float: bool, what: &str) {
    assert_eq!(stats.count, u64::try_from(values.len()).unwrap(), "{what}");
    assert_eq!((stats.null_count, stats.nan_count), (0, 0), "{what}");
    if float {
        let sum = exact_sum(values.iter().map(|&b| f(b)));
        assert_eq!(stats.sum, sum, "{what}");
        let lo = values.iter().map(|&b| f(b)).min_by(f64::total_cmp);
        let hi = values.iter().map(|&b| f(b)).max_by(f64::total_cmp);
        let range = stats.range.map(|(a, b)| {
            (
                f64::from_le_bytes(a[..8].try_into().unwrap()),
                f64::from_le_bytes(b[..8].try_into().unwrap()),
            )
        });
        assert_eq!(range, lo.zip(hi), "{what}");
    } else {
        let sum: i128 = values.iter().map(|&b| i128::from(t(b))).sum();
        #[expect(clippy::cast_precision_loss, reason = "small sums, exact")]
        let sum = sum as f64;
        assert_eq!(stats.sum, sum, "{what}");
        let lo = values.iter().map(|&b| t(b)).min();
        let hi = values.iter().map(|&b| t(b)).max();
        let range = stats.range.map(|(a, b)| {
            (
                i64::from_le_bytes(a[..8].try_into().unwrap()),
                i64::from_le_bytes(b[..8].try_into().unwrap()),
            )
        });
        assert_eq!(range, lo.zip(hi), "{what}");
    }
}

/// Builds the rows and checks every stored column and the largest multiplicity against
/// the rows grouped by pair here.
fn check_case(name: &str, rows: &[Row], case: &Case<'_>) -> Report {
    let graph = case.graph;
    let (bytes, report) = build_bytes(case, &text(rows)).unwrap_or_else(|e| panic!("{name}: {e}"));
    let verified = verify(
        &MemorySource::new(&bytes[..]),
        Depth::Deep,
        &Memory::unlimited(),
    )
    .unwrap();
    assert!(
        verified.problems.is_empty(),
        "{name}: {:?}",
        verified.problems
    );
    assert!(
        verified.unchecked.iter().all(|u| !u.contains("values")),
        "{name}"
    );
    let back = read_back(&bytes);
    let file = Container::open(MemorySource::new(&bytes[..])).unwrap();

    // The oracle: each pair's rows in input order, keyed by its ends as the list of `x`
    // holds it.
    let mut pairs: BTreeMap<(u32, u32), Vec<Row>> = BTreeMap::new();
    for r in rows {
        if r.u == r.v && graph.self_loops == SelfLoops::Drop {
            continue;
        }
        let key = if graph.directed {
            (r.u, r.v)
        } else {
            (r.u.min(r.v), r.u.max(r.v))
        };
        pairs.entry(key).or_default().push(*r);
    }
    let pair_of = |x: u32, y: u32| {
        let key = if graph.directed {
            (x, y)
        } else {
            (x.min(y), x.max(y))
        };
        &pairs[&key]
    };
    // The out-adjacency, and the in-adjacency whose entry (y, x) is the pair (x, y): the
    // same values, each in its adjacency's order.
    let adjacencies = [
        ("adjacency.out", Some(&back.lists), false),
        ("adjacency.in", back.in_lists.as_ref(), true),
    ];
    assert_eq!(back.in_lists.is_some(), graph.directed, "{name}");
    for (adjacency, lists, reversed) in adjacencies {
        let Some(lists) = lists else { continue };
        let name = &format!("{name}: {adjacency}");
        let scope = |s: &str| format!("{adjacency}.{s}");
        let get = |s: &str, n: &str| column(&file, &scope(s), n);
        let (wn, tn) = ("column 3", "column 4");
        let mut entry = 0;
        let mut event = 0;
        let mut checked = Vec::new();
        for (id, list) in lists.iter().enumerate() {
            let x: u32 = back.keys[id].parse().unwrap();
            for &(target, m) in list {
                let y: u32 = back.keys[usize::try_from(target).unwrap()].parse().unwrap();
                let rows = if reversed {
                    pair_of(y, x)
                } else {
                    pair_of(x, y)
                };
                checked.push((entry, event, rows.clone(), m));
                entry += 1;
                event += usize::try_from(m).unwrap();
            }
        }
        let at = |values: &[u64], i: usize| values[i];
        match graph.duplicates {
            Duplicates::Events => {
                let weights = case.weight.then(|| get("event", wn));
                let sums = case.weight.then(|| get("pair", wn));
                let times = case.time.then(|| get("event", tn));
                for (e, ev, rows, m) in &checked {
                    let mut order = rows.clone();
                    if case.time {
                        order.sort_by_key(|r| r.t);
                    }
                    assert_eq!(*m, u64::try_from(rows.len()).unwrap(), "{name}");
                    for (k, r) in order.iter().enumerate() {
                        if let Some((w, _)) = &weights {
                            assert_eq!(at(w, ev + k), stored(r.w), "{name}: event weight");
                        }
                        if let Some((ts, _)) = &times {
                            assert_eq!(t(at(ts, ev + k)), r.t, "{name}: event time");
                        }
                    }
                    if let Some((s, _)) = &sums {
                        let sum = exact_sum(rows.iter().map(|r| r.w));
                        assert_eq!(at(s, *e), stored(sum), "{name}: pair sum");
                    }
                }
                for (column, float) in [(weights, true), (sums, true), (times, false)] {
                    if let Some((values, stats)) = column {
                        check_stats(&stats, &values, float, name);
                    }
                }
            }
            Duplicates::Collapse => {
                let kept = case.weight.then(|| get("pair", wn));
                let times = case.time.then(|| get("pair", tn));
                for (e, _, rows, _) in &checked {
                    if let Some((w, _)) = &kept {
                        assert_eq!(at(w, *e), stored(rows[0].w), "{name}: kept weight");
                    }
                    if let Some((ts, _)) = &times {
                        assert_eq!(t(at(ts, *e)), rows[0].t, "{name}: kept time");
                    }
                }
                for (column, float) in [(kept, true), (times, false)] {
                    if let Some((values, stats)) = column {
                        check_stats(&stats, &values, float, name);
                    }
                }
            }
            Duplicates::Sum => {
                let sums = case.weight.then(|| get("pair", wn));
                let edges = get("pair", "edges");
                let first = case.time.then(|| get("pair", "first"));
                let last = case.time.then(|| get("pair", "last"));
                for (e, _, rows, _) in &checked {
                    assert_eq!(
                        at(&edges.0, *e),
                        u64::try_from(rows.len()).unwrap(),
                        "{name}"
                    );
                    if let Some((s, _)) = &sums {
                        let sum = exact_sum(rows.iter().map(|r| r.w));
                        assert_eq!(at(s, *e), stored(sum), "{name}: summed weight");
                    }
                    let times = rows.iter().map(|r| r.t);
                    if let (Some((a, _)), Some((b, _))) = (&first, &last) {
                        assert_eq!(t(at(a, *e)), times.clone().min().unwrap(), "{name}: first");
                        assert_eq!(t(at(b, *e)), times.max().unwrap(), "{name}: last");
                    }
                }
                check_stats(&edges.1, &edges.0, false, name);
                for (column, float) in [(sums, true), (first, false), (last, false)] {
                    if let Some((values, stats)) = column {
                        check_stats(&stats, &values, float, name);
                    }
                }
            }
        }
    }

    // The largest multiplicity, and the degree of § 3 by value, over every node read.
    let most = pairs.values().map(Vec::len).max().unwrap_or(0);
    let most = if graph.duplicates == Duplicates::Collapse {
        most.min(1)
    } else {
        most
    };
    assert_eq!(
        back.parameters["multiplicity.max"],
        most.to_string(),
        "{name}"
    );
    assert_eq!(
        report.multiplicity_max,
        u64::try_from(most).unwrap(),
        "{name}"
    );
    report
}

fn cases(directed: bool, budget: u64, tuning: &BuildTuning) -> Vec<Case<'_>> {
    let mut out = Vec::new();
    for graph in all_options(directed) {
        for (weight, time) in [(true, true), (true, false), (false, true), (false, false)] {
            out.push(Case {
                graph,
                weight,
                time,
                budget,
                tuning,
                in_adjacency: true,
                threads: 4,
            });
        }
    }
    out
}

/// Every graph of the CI corpus, every option, weight and time, in memory. Four
/// threads share the graphs, one in four each.
#[test]
fn the_stored_columns_are_the_oracle_s() {
    let all: Vec<_> = specs(Tier::Ci).into_iter().enumerate().collect();
    std::thread::scope(|s| {
        for k in 0..4 {
            let all = &all;
            s.spawn(move || {
                for (i, spec) in all.iter().skip(k).step_by(4) {
                    let g = generate(spec);
                    let rows = rows_of(&g.src, &g.dst, widen(*i));
                    for case in cases(g.directed, 1 << 30, &SMALL) {
                        check_case(&g.name, &rows, &case);
                    }
                }
            });
        }
    });
}

/// The same with tiny buckets and a budget that makes the larger graphs spill.
#[test]
fn the_stored_columns_are_the_oracle_s_with_spills() {
    let mut spilled = 0;
    for (i, spec) in specs(Tier::Ci).into_iter().enumerate().step_by(3) {
        let g = generate(&spec);
        let rows = rows_of(&g.src, &g.dst, widen(i));
        for case in cases(g.directed, 3 << 20, &SPILLING) {
            let report = check_case(&g.name, &rows, &case);
            spilled += u64::from(report.regime == Regime::OnDisk);
        }
    }
    assert!(spilled > 0, "no build spilled");
}

/// A graph of 6,000 rows with repeated pairs, loops and hubs, with both columns: the
/// same bytes at 1, 4 and 16 threads, in memory and with spills, under every option.
#[test]
fn columns_do_not_depend_on_threads_or_budget() {
    let mut rng = SplitMix64::new(7);
    let (mut src, mut dst) = (Vec::new(), Vec::new());
    for i in 0..6_000_u32 {
        let u = if i % 7 == 0 {
            rng.below_u32(5)
        } else {
            rng.below_u32(900)
        };
        src.push(u);
        dst.push(if i % 13 == 0 { u } else { rng.below_u32(900) });
    }
    let rows = rows_of(&src, &dst, 3);
    let text = text(&rows);
    for directed in [false, true] {
        for graph in all_options(directed) {
            let mut seen = Vec::new();
            for (budget, tuning) in [(1 << 30, &BUILD_TUNING), (4 << 20, &SPILLING)] {
                for threads in [1, 4, 16] {
                    let case = Case {
                        graph,
                        weight: true,
                        time: true,
                        budget,
                        tuning,
                        in_adjacency: true,
                        threads,
                    };
                    let (bytes, report) = build_bytes(&case, &text).unwrap();
                    seen.push((bytes, report.regime));
                }
            }
            assert!(
                seen.iter().any(|s| s.1 == Regime::OnDisk),
                "{graph:?}: nothing spilled"
            );
            assert!(
                seen.windows(2).all(|w| w[0].0 == w[1].0),
                "{graph:?}: the bytes differ"
            );
        }
    }
}

/// A directed graph whose pairs repeat, with two values per event, builds at a budget
/// below the bytes of one of its columns: the transposition reads the out-adjacency one
/// block of its index at a time and its columns a piece at a time, so what it holds does
/// not grow with the graph's events. The bytes are those of a build with room.
#[test]
fn the_transposition_fits_a_budget_below_one_column() {
    const EVENTS: u32 = 1_000_000;
    // 2,000 nodes with 20 targets each, every pair 25 times.
    let rows: Vec<Row> = (0..EVENTS)
        .map(|i| {
            let u = i % 2_000;
            Row {
                u,
                v: (u * 31 + i / 2_000 % 20 * 97) % 2_000,
                w: f64::from(i % 64) / 16.0,
                t: i64::from(i % 6),
            }
        })
        .collect();
    let text = text(&rows);
    let budget = u64::from(EVENTS) * 8 * 3 / 4;
    let case = |budget, tuning| Case {
        graph: GraphOptions {
            directed: true,
            ..GraphOptions::default()
        },
        weight: true,
        time: true,
        budget,
        tuning,
        in_adjacency: true,
        threads: 4,
    };
    let build = |case: &Case<'_>| {
        build_chunked(case, &text, MemorySource::new(Vec::new()), 1 << 10)
            .map(|(sink, report)| (sink.into_inner(), report))
    };
    let (reference, _) = build(&case(1 << 30, &BUILD_TUNING)).unwrap();
    let (bytes, report) = build(&case(budget, &SPILLING)).unwrap();
    assert_eq!(report.regime, Regime::OnDisk);
    assert!(bytes == reference, "the budget changed the bytes");
}

/// A write that fails at any point of the output, the columns of both adjacencies
/// included, ends the build with an error and leaves no graph in the sink.
#[test]
fn a_failed_write_of_a_column_leaves_no_graph() {
    let rows = rows_of(&[1, 2, 2, 3, 1, 4], &[2, 3, 3, 1, 2, 4], 9);
    let text = text(&rows);
    for duplicates in [Duplicates::Events, Duplicates::Sum] {
        let case = Case {
            graph: GraphOptions {
                directed: true,
                duplicates,
                ..GraphOptions::default()
            },
            weight: true,
            time: true,
            budget: 1 << 30,
            tuning: &BUILD_TUNING,
            in_adjacency: true,
            threads: 4,
        };
        let sink = |ok| FailingSink {
            inner: MemorySource::new(Vec::new()),
            ok,
            written: 0,
        };
        let total = build_into(&case, &text, sink(u64::MAX)).unwrap().0.written;
        for ok in (0..total).step_by(4096) {
            let mut failing = sink(ok);
            let result = build_into(&case, &text, &mut failing);
            assert!(
                matches!(result, Err(BuildError::Container(_))),
                "failing after {ok} bytes: {result:?}"
            );
            assert!(
                Container::open(failing.inner).is_err(),
                "failing after {ok} bytes"
            );
        }
    }
}

/// The in-adjacency added to a file built without it, columns included, is the one the
/// build writes: in memory and with spills, under every `duplicates` option.
#[test]
fn the_in_adjacency_added_later_has_the_columns_the_build_writes() {
    let mut rng = SplitMix64::new(11);
    let (src, dst): (Vec<u32>, Vec<u32>) = (0..400)
        .map(|_| (rng.below_u32(40), rng.below_u32(40)))
        .unzip();
    let text = text(&rows_of(&src, &dst, 5));
    for duplicates in [Duplicates::Events, Duplicates::Collapse, Duplicates::Sum] {
        let case = Case {
            graph: GraphOptions {
                directed: true,
                duplicates,
                ..GraphOptions::default()
            },
            weight: true,
            time: true,
            budget: 1 << 30,
            tuning: &SMALL,
            in_adjacency: true,
            threads: 4,
        };
        let (reference, _) = build_bytes(&case, &text).unwrap();
        let without = Case {
            in_adjacency: false,
            ..case
        };
        let (without, _) = build_bytes(&without, &text).unwrap();
        let sections = |bytes: &[u8]| -> Vec<(String, [u8; 32])> {
            let file = Container::open(MemorySource::new(bytes)).unwrap();
            file.entries()
                .iter()
                .filter(|e| e.name.starts_with("adjacency.in."))
                .map(|e| (e.name.to_string(), e.hash))
                .collect()
        };
        assert!(
            sections(&reference)
                .iter()
                .any(|(n, _)| n.contains("/arrow/"))
        );
        for (budget, tuning) in [(1 << 30, &BUILD_TUNING), (3 << 20, &SPILLING)] {
            let memory = Memory::from(Arc::new(Budget::new(budget)));
            let threads = NonZeroUsize::new(4).unwrap();
            let sink = MemorySource::new(without.clone());
            let (sink, added) =
                add_tuned(sink, &memory, &MemoryScratch, threads, &Silent, tuning).unwrap();
            assert!(added);
            let bytes = sink.into_inner();
            assert_eq!(sections(&bytes), sections(&reference), "{duplicates:?}");
            let verified = verify(
                &MemorySource::new(&bytes[..]),
                Depth::Deep,
                &Memory::unlimited(),
            )
            .unwrap();
            assert!(verified.problems.is_empty(), "{:?}", verified.problems);
        }
    }
}

/// The bytes a stage of `needs` holds: its holders, each exact.
fn stage_peak(needs: &BuildNeeds) -> u64 {
    needs
        .stages
        .iter()
        .map(|s| s.needs.iter().map(|n| n.least).sum::<u64>())
        .max()
        .unwrap_or(0)
}

/// The progress of an addition of the in-adjacency within a ledger of `ledger` bytes on
/// `threads` threads, decided at the transposition's cut by the plan of what it counted
/// ([`Transposition::needs`]): refused there where a stage does not fit the ledger. With
/// a `top`, it keeps the smallest ledger the plan fits, and the ledgers above it, up to
/// `top`, where the blocks of out-lists in flight of a stage change.
struct Planned {
    ledger: u64,
    threads: usize,
    top: Option<u64>,
    refused: AtomicBool,
    found: OnceLock<(u64, Vec<u64>)>,
}

impl Progress for Planned {
    fn transposition(&self, cut: &Transposition<'_>) -> Result<Resources, InsufficientBudget> {
        let needs = |ledger| cut.needs(self.threads, ledger);
        if let Some(top) = self.top {
            let _ = self.found.set(planned_least(&needs, top));
        }
        let peak = stage_peak(&needs(self.ledger));
        if peak > self.ledger {
            self.refused.store(true, Ordering::Relaxed);
            return Err(InsufficientBudget::new("ingest", peak, self.ledger));
        }
        Ok(cut.resources())
    }
}

/// The smallest ledger at which the stages of `needs` fit, and ledgers above it, up to
/// `top`, where the blocks of out-lists in flight of a stage change: at least one of each
/// group of changes that lie close together.
fn planned_least(needs: &dyn Fn(u64) -> BuildNeeds, top: u64) -> (u64, Vec<u64>) {
    let fits = |ledger| stage_peak(&needs(ledger)) <= ledger;
    let (mut below, mut above) = (0, top);
    assert!(fits(above), "the plan fits no ledger up to {above}");
    while above - below > 1 {
        let mid = below.midpoint(above);
        if fits(mid) {
            above = mid;
        } else {
            below = mid;
        }
    }
    let in_flight = |ledger| -> Vec<u64> {
        let needs = needs(ledger);
        let stages = needs.stages.iter().flat_map(|s| &s.needs);
        let blocks = stages.filter(|n| n.name == "out-lists in flight");
        blocks.map(|n| n.least).collect()
    };
    // A change between two ledgers is found by halving. Near a change the blocks in
    // flight can fall and rise again as the ledger grows: one change of these is found.
    let mut switches = Vec::new();
    let mut spans = vec![(above, in_flight(above), top, in_flight(top))];
    while let Some((lo, at_lo, hi, at_hi)) = spans.pop() {
        if at_lo == at_hi {
            continue;
        }
        if hi - lo == 1 {
            switches.push(hi);
        } else {
            let mid = lo.midpoint(hi);
            let at_mid = in_flight(mid);
            spans.extend([(lo, at_lo, mid, at_mid.clone()), (mid, at_mid, hi, at_hi)]);
        }
    }
    switches.sort_unstable();
    (above, switches)
}

/// How an addition of the in-adjacency ends.
#[derive(Debug, PartialEq, Eq)]
enum Added {
    /// It completed, with the file's bytes.
    Done(Vec<u8>),
    /// Refused at the transposition's cut.
    AtCut,
    /// A reservation was refused with this message.
    Failed(String),
}

/// The graph file in `sink`, with a provenance that lacks the parameter `name`.
fn without_parameter(sink: MemorySource<Vec<u8>>, name: &str) -> MemorySource<Vec<u8>> {
    let mut record = Container::open(&sink)
        .unwrap()
        .read_provenance(PROVENANCE)
        .unwrap();
    assert!(record.parameters.remove(name).is_some());
    let mut writer = Writer::update(sink).unwrap();
    let sections: Vec<String> = (writer.entries())
        .filter(|entry| entry.provenance.as_deref() == Some(PROVENANCE))
        .map(|entry| entry.name.to_string())
        .collect();
    for section in &sections {
        writer.set_provenance(section, None).unwrap();
    }
    writer.remove(PROVENANCE).unwrap();
    writer.add_provenance(PROVENANCE, &record).unwrap();
    for section in &sections {
        writer.set_provenance(section, Some(PROVENANCE)).unwrap();
    }
    writer.commit().unwrap();
    writer.into_sink()
}

/// Times are stored as they are written, or in nanoseconds or microseconds since 1970, in
/// each column made of them, also when the in-adjacency is added later; and what the read
/// remarks is in the report and in the provenance.
#[test]
fn times_are_stored_in_the_unit_that_they_were_read_in() {
    use everygraph_format::columns::{ColumnType, TimeUnit as Stored};
    use everygraph_ingest::text::{IdType, Remarks, TimeUnit};
    let micros = ColumnType::Timestamp(Stored::Microsecond);
    let threads = NonZeroUsize::MIN;
    for (times, unit, ty, stored) in [
        (["20", "7"], None, ColumnType::Int64, [20, 7]),
        (
            ["20.0000001", "7"],
            Some(TimeUnit::Seconds),
            micros,
            [20_000_000, 7_000_000],
        ),
        (
            ["20", "7"],
            Some(TimeUnit::Milliseconds),
            micros,
            [20_000, 7_000],
        ),
        (["20", "7"], Some(TimeUnit::Microseconds), micros, [20, 7]),
        (
            ["20", "7"],
            Some(TimeUnit::Nanoseconds),
            ColumnType::Timestamp(Stored::Nanosecond),
            [20, 7],
        ),
        (
            ["1970-01-01T00:00:20Z", "1970-01-01T00:00:07"],
            None,
            micros,
            [20_000_000, 7_000_000],
        ),
    ] {
        let [late, early] = times;
        let text = format!("# c\nfrom,to,w,t\n1,02,9007199254740993,{late}\n1,2,1,{early}\n");
        let options = TextOptions {
            weight: Some("w".into()),
            time: Some("t".into()),
            time_unit: unit,
            ids: IdType::Integer,
            ..TextOptions::default()
        };
        for (duplicates, scope, columns) in [
            (
                Duplicates::Events,
                "event",
                vec![("t", [stored[1], stored[0]].to_vec())],
            ),
            (
                Duplicates::Sum,
                "pair",
                vec![("first", vec![stored[1]]), ("last", vec![stored[0]])],
            ),
        ] {
            let build = |in_adjacency| {
                let reader = open_with_chunk(MemorySource::new(text.as_bytes()), &options, 16);
                let graph = GraphOptions {
                    directed: true,
                    self_loops: SelfLoops::Drop,
                    duplicates,
                };
                let mut options = BuildOptions::new(graph, threads);
                options.in_adjacency = in_adjacency;
                let (memory, sink) = (Memory::unlimited(), MemorySource::new(Vec::new()));
                build_tuned(
                    &reader.unwrap(),
                    &options,
                    &memory,
                    &MemoryScratch,
                    sink,
                    &Silent,
                    &BUILD_TUNING,
                )
                .and_then(|built| built.commit(Provenance::default()))
                .unwrap()
            };
            let (both, report) = build(true);
            let (sink, _) = add_in_adjacency(
                build(false).0,
                &Memory::unlimited(),
                &MemoryScratch,
                threads,
                &Silent,
            )
            .unwrap();
            // A file whose provenance does not say how its times were read, as those from
            // before that was a parameter: the column says it.
            let older = without_parameter(build(false).0, "time_unit");
            let (older, added) = add_in_adjacency(
                older,
                &Memory::unlimited(),
                &MemoryScratch,
                threads,
                &Silent,
            )
            .unwrap();
            assert!(added);
            for bytes in [both.into_inner(), sink.into_inner(), older.into_inner()] {
                let file = Container::open(MemorySource::new(&bytes[..])).unwrap();
                for adjacency in ["adjacency.out", "adjacency.in"] {
                    for (name, values) in &columns {
                        let scope = format!("{adjacency}.{scope}");
                        let layout = SectionNames::new(&scope, name).layout;
                        let layout = file.section(&layout).unwrap().as_slice().unwrap().to_vec();
                        let found = ColumnLayout::parse(&layout).unwrap().ty();
                        assert_eq!(found, ty, "{times:?} {unit:?}");
                        let found = column(&file, &scope, name).0;
                        assert_eq!(
                            found.into_iter().map(t).collect::<Vec<_>>(),
                            *values,
                            "{times:?} {unit:?}"
                        );
                    }
                }
            }
            let remarks = Remarks {
                comments: 1,
                leading_zeros: 1,
                rounded_weights: 1,
                truncated_times: u64::from(late.contains('.')),
                ..Remarks::default()
            };
            assert_eq!(report.remarks, remarks);
            let counts: BTreeMap<_, _> = report.counts().into_iter().collect();
            let of = |key: &str| counts[&*format!("counts.{key}")];
            assert_eq!(
                ["comments", "leading_zeros", "rounded_weights", "not_utf8"].map(of),
                [1, 1, 1, 0]
            );
            assert_eq!(of("truncated_times"), remarks.truncated_times);
        }
    }
}

/// A graph file built from `text` without its in-adjacency (the weight in column 2 and
/// the time in column 3, as `weight` and `time` say), and the in-adjacency added to it
/// on `threads` threads within ledgers its own plan derives ([`Planned`]): one byte
/// below the smallest ledger that plan fits it is refused at the cut; at that ledger,
/// and at each ledger above it where [`planned_least`] finds that the blocks in flight
/// change, and a byte below, it completes, with the bytes of an addition with no limit, on
/// a sink held in memory and on one that is not (whose blocks in flight hold their records
/// too). Returns that smallest ledger on the sink in memory, and the file without the
/// in-adjacency.
fn added_at_its_planned_least(
    text: &[u8],
    (weight, time): (bool, bool),
    threads: usize,
) -> (u64, Vec<u8>) {
    let options = TextOptions {
        delimiter: Delimiter::Byte(b'\t'),
        weight: weight.then(|| "3".to_owned()),
        time: time.then(|| "4".to_owned()),
        ..TextOptions::default()
    };
    let reader = open_with_chunk(MemorySource::new(text), &options, 1 << 22).unwrap();
    let graph = GraphOptions {
        directed: true,
        ..GraphOptions::default()
    };
    let mut build = BuildOptions::new(graph, NonZeroUsize::new(threads).unwrap());
    build.in_adjacency = false;
    let without = build_tuned(
        &reader,
        &build,
        &Memory::unlimited(),
        &MemoryScratch,
        MemorySource::new(Vec::new()),
        &Silent,
        &BUILD_TUNING,
    )
    .and_then(|u| u.commit(Provenance::default()))
    .unwrap()
    .0
    .into_inner();
    let add = |ledger: u64, mapped: bool, top: Option<u64>| {
        let memory = Memory::from(Arc::new(Budget::new(ledger)));
        let planned = Planned {
            ledger,
            threads,
            top,
            refused: AtomicBool::new(false),
            found: OnceLock::new(),
        };
        let sink = MemorySource::new(without.clone());
        let added = if mapped {
            add_in_adjacency(sink, &memory, &MemoryScratch, build.threads, &planned)
                .map(|(sink, _)| sink.into_inner())
        } else {
            let sink = FailingSink {
                inner: sink,
                ok: u64::MAX,
                written: 0,
            };
            add_in_adjacency(sink, &memory, &MemoryScratch, build.threads, &planned)
                .map(|(sink, _)| sink.inner.into_inner())
        };
        let ended = match added {
            Ok(bytes) => Added::Done(bytes),
            Err(_) if planned.refused.load(Ordering::Relaxed) => Added::AtCut,
            Err(e) => Added::Failed(e.to_string()),
        };
        (ended, planned.found.into_inner())
    };
    let (mut least_mapped, mut reference) = (0, None);
    for mapped in [true, false] {
        let (unlimited, found) = add(1 << 40, mapped, Some(1 << 30));
        let Added::Done(unlimited) = unlimited else {
            panic!("mapped {mapped}: {unlimited:?} with no limit");
        };
        let reference = reference.get_or_insert(unlimited.clone());
        assert!(unlimited == *reference, "mapped {mapped}: other bytes");
        let (least, switches) = found.expect("the transposition's cut");
        let (below, _) = add(least - 1, mapped, None);
        assert_eq!(below, Added::AtCut, "mapped {mapped} at {}", least - 1);
        let mut ledgers = vec![least];
        ledgers.extend(switches.iter().flat_map(|&s| [s - 1, s]));
        ledgers.retain(|&l| l >= least);
        ledgers.sort_unstable();
        ledgers.dedup();
        for ledger in ledgers {
            match add(ledger, mapped, None).0 {
                Added::Done(bytes) => assert!(
                    bytes == unlimited,
                    "mapped {mapped} at {ledger}: not the bytes of an addition with no limit"
                ),
                other => panic!("mapped {mapped} at {ledger} (least {least}): {other:?}"),
            }
        }
        if mapped {
            least_mapped = least;
        }
    }
    (least_mapped, without)
}

/// Rows `u v weight time`, `f` giving the pair of row `i`.
fn text_of(n: u64, f: &dyn Fn(u64) -> (u64, u64)) -> Vec<u8> {
    (0..n)
        .flat_map(|i| {
            let (u, v) = f(i);
            format!("{u}\t{v}\t{}\t{}\n", i % 64, i % 6).into_bytes()
        })
        .collect()
}

/// The transposition, added alone, completes at the smallest ledger the plan of its cut
/// fits and at the switches of its blocks in flight that the search finds above it
/// ([`added_at_its_planned_least`]), for 2,400,000 rows `8+s h` (`h` below 8, `s` below
/// 300,000) and no column: eight in-lists of 300,000 nodes. The graph identity is computed
/// from the out-adjacency alone, so the in-lists do not size it: the least is the same on 1
/// and 8 threads (pinned), and one byte below it the transposition without its checkpoint is
/// refused for its largest bucket of lists.
#[test]
fn the_transposition_completes_at_the_least_its_cut_plans() {
    let in_hubs = text_of(2_400_000, &|i| (8 + i / 8, i % 8));
    let none = (false, false);
    let (one, _) = added_at_its_planned_least(&in_hubs, none, 1);
    let (eight, without) = added_at_its_planned_least(&in_hubs, none, 8);
    // The place of a buffer is shorter where addresses have 32 bits.
    let least = if usize::BITS == 64 {
        6_956_363
    } else {
        6_954_554
    };
    assert_eq!((one, eight), (least, least));
    let memory = Memory::from(Arc::new(Budget::new(eight - 1)));
    let pool = NonZeroUsize::new(8).unwrap();
    let sink = MemorySource::new(without);
    let refused = add_in_adjacency(sink, &memory, &MemoryScratch, pool, &Silent)
        .map(|_| ())
        .unwrap_err();
    assert!(
        refused.to_string().contains("the largest bucket of lists"),
        "{refused}"
    );
}

/// As [`the_transposition_completes_at_the_least_its_cut_plans`], for a node with 900,000
/// targets, and 1,800,000 rows among them, one weight column, 8 threads: the counting pass
/// reads 8 blocks of out-lists at once from 34,382,260 on, where the items' pass reads
/// fewer. The columns are opened beside the blocks the items' pass reads, not beside the
/// counting pass's blocks and the counts (it failed past its cut there; with 700,000
/// targets it does not, so a smaller hub would not catch it).
#[test]
fn the_transposition_of_a_hub_completes_at_the_least_its_cut_plans() {
    const HUB: u64 = 900_000;
    let out_hub = text_of(3 * HUB, &|i| match i {
        0..HUB => (0, 1 + i),
        _ => (1 + i % HUB, 1 + (i * 7_919 + i / HUB) % HUB),
    });
    added_at_its_planned_least(&out_hub, (true, false), 8);
}
