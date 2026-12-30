// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The build: its first pass, its stages and its cut.

use std::num::NonZeroUsize;

use everygraph_core::Budget;
use everygraph_core::widen;

use crate::support::dictionary::{Files, splitmix};
use crate::{alone, counting, ledger, scope};

/// What a build may hold without a reservation, on any number of threads: small vectors of
/// the control flow and of the file's metadata, at most 15 KiB (exploratory), and about twice
/// that here. The parts of a build run on the threads of its caller (`par::with_threads`): a
/// pool for each part would leave 2 KiB a thread of each, which the next ones free.
pub(crate) const UNRESERVED: u64 = 32 << 10;

/// The tallies of a first pass hold no more heap than the plan counts for them
/// (`build::needs::tallies_bytes`): each block's counts, the first problems kept, the
/// problems of the block being added to them, and, while they are summarized, the
/// problems moved to their blocks and the summary's. Each problem with a full excerpt,
/// the blocks recorded last to first and then again; with the longest name that a column can
/// have, and with a short one, where the most is held as the list of the problems grows.
#[test]
fn the_tallies_hold_no_more_heap_than_they_count() {
    let _alone = alone();
    use everygraph_core::{MemorySource, Pages};
    use everygraph_format::columns::MAX_NAME_BYTES;
    use everygraph_ingest::hooks::open_with_chunk;
    use everygraph_ingest::table::EdgeTable as _;
    use everygraph_ingest::text::{Header, IdType, OnInvalid, TextOptions};

    if cfg!(miri) {
        return;
    }
    scope(|| {
        for long in [MAX_NAME_BYTES, 1] {
            let mut text = format!("{}\t{}\n", "a".repeat(long), "b".repeat(long));
            // Enough rows for a table of edges.
            for i in 0..10 {
                text.push_str(&format!("{i}\t{i}\n"));
            }
            for i in 0..600 {
                // The target is not a number: a problem in the column named `bbb…`.
                text.push_str(&format!("{i}\t{}\n", "z".repeat(300)));
            }
            let options = TextOptions {
                header: Header::Present,
                ids: IdType::Integer,
                on_invalid: OnInvalid::Skip,
                ..TextOptions::default()
            };
            let source = MemorySource::new(text.into_bytes());
            let reader = open_with_chunk(source, &options, 1 << 12).unwrap();
            let blocks = reader.blocks().unwrap().expect("plain text");
            assert!(blocks > 8, "{blocks} blocks");
            let mut buffers = reader.block_buffers(Pages::HEAP);
            let (tally, problems) = (reader.block_sizes().tally, reader.problems_bytes());
            // And the fields of a line that each piece read lists: 8 of 24 bytes.
            let counts = widen(blocks) * tally + 8 * 24;
            let start = counting::start();
            let mut tallies = reader.tallies(blocks);
            for block in (0..blocks).rev().chain(0..blocks) {
                let read = reader.read_block_into(block, &mut buffers).unwrap().tally();
                tallies.record(block, read);
            }
            let recorded = u64::try_from(counting::peak() - start).unwrap();
            let summary = reader.summarize(tallies.into_tallies()).unwrap();
            let summarized = u64::try_from(counting::peak() - start).unwrap();
            assert_eq!(summary.invalid_rows, 600);
            assert_eq!(summary.problems.len(), 10);
            let named = summary.problems[0].column.as_ref().unwrap();
            assert_eq!(named.len(), long);
            assert!(
                recorded <= counts + 2 * problems,
                "recorded: {recorded} bytes, counted {counts} + 2 × {problems}"
            );
            assert!(
                summarized <= counts + 4 * problems,
                "summarized: {summarized} bytes, counted {counts} + 4 × {problems}"
            );
        }
    });
}

/// The heap of whole builds, against their budget: a directed and an undirected random
/// graph, built in memory. Printed, so that two revisions of the build can be
/// compared.
#[test]
fn the_heap_of_a_build_stays_within_its_budget() {
    let _alone = alone();
    // Miri checks the counting allocator in `the_heap_stays_within_the_budget`.
    if cfg!(miri) {
        return;
    }
    use everygraph_core::{Memory, MemorySource};
    use everygraph_format::container::Provenance;
    use everygraph_ingest::build::{BuildOptions, GraphOptions, Silent, build};
    use everygraph_ingest::ids::MemoryScratch;
    use everygraph_ingest::text::{TextOptions, TextReader};

    scope(|| {
        let nodes = 50_000_u64;
        let text: String = (0..400_000_u64)
            .map(|i| {
                let (u, v) = (splitmix(2 * i) % nodes, splitmix(2 * i + 1) % nodes);
                format!("{u} {v}\n")
            })
            .collect();
        for directed in [false, true] {
            let budget = 256_u64 << 20;
            let ledger = std::sync::Arc::new(Budget::new(budget));
            let memory = Memory::from(ledger.clone());
            let source = MemorySource::new(text.as_bytes());
            let reader =
                TextReader::open_within(source, &TextOptions::default(), &Memory::unlimited())
                    .unwrap();
            let graph = GraphOptions {
                directed,
                ..GraphOptions::default()
            };
            let options = BuildOptions::new(graph, NonZeroUsize::new(4).unwrap());
            let start = counting::start();
            let sink = MemorySource::new(Vec::with_capacity(16 << 20));
            let built = build(&reader, &options, &memory, &MemoryScratch, sink, &Silent).unwrap();
            let (sink, _) = built.commit(Provenance::default()).unwrap();
            let heap = counting::peak() - start;
            #[expect(clippy::print_stderr, reason = "the peak is the test's report")]
            {
                eprintln!(
                    "build, directed {directed}: heap peak {heap} B, ledger peak {} B, file {} B",
                    ledger.peak(),
                    sink.into_inner().len()
                );
            }
            assert!(
                u64::try_from(heap).unwrap() <= budget,
                "heap {heap} above the budget {budget}"
            );
        }
    });
}

/// One build of [`every_reservation_of_a_build_covers_its_heap`].
#[derive(Clone, Copy, Debug)]
struct Build {
    /// Text keys (`k17`) instead of integers.
    text: bool,
    /// Half the rows end at one of eight hubs.
    hubs: bool,
    /// A weight column, so that every item carries one.
    weight: bool,
    /// A time column after it.
    time: bool,
    directed: bool,
    duplicates: everygraph_ingest::build::Duplicates,
    threads: usize,
    /// Items held in memory at most: below the items, the build spills.
    resident_items: u64,
    /// Out-list entries the transposition reads per block at least.
    transpose_block: u64,
    /// Whether the mapped rows may be kept between passes.
    cache_rows: bool,
    /// Bytes of a block of the text, of its longest line and three rows a piece
    /// (`open_with_chunk`); 0 for the product's sizes.
    chunk: usize,
    /// A limit to the ledger: a small one cuts the items into many small buckets.
    ledger: Option<u64>,
    /// Times each row is written.
    repeats: u64,
}

const NODES: u64 = 50_000;
const ROWS: u64 = 400_000;

/// The edge list of `build`: `ROWS` rows over `NODES` nodes, with repeated rows, each
/// written `build.repeats` times.
fn edge_list(build: &Build) -> String {
    use std::fmt::Write;
    let mut text = String::new();
    for i in 0..ROWS {
        let (a, b) = (splitmix(2 * i), splitmix(2 * i + 1));
        let u = a % NODES;
        let v = if build.hubs && b % 2 == 0 {
            b % 8
        } else {
            b % NODES
        };
        let key = |x: u64| {
            if build.text {
                format!("k{x}")
            } else {
                x.to_string()
            }
        };
        let _ = write!(text, "{} {}", key(u), key(v));
        if build.weight {
            let _ = write!(text, " {}", a % 100);
        }
        if build.time {
            let _ = write!(text, " {}", 1_600_000_000 + b % 100_000);
        }
        text.push('\n');
    }
    if build.repeats > 1 {
        text = text
            .lines()
            .flat_map(|line| (0..build.repeats).map(move |_| line))
            .fold(String::new(), |mut all, line| {
                all.push_str(line);
                all.push('\n');
                all
            });
    }
    text
}

/// Runs `build` under a ledger in a scope of the counting allocator, on a pool of its
/// threads: returns the heap beyond the ledger by phase, and the purposes whose
/// reservations the build's plan (`everygraph_ingest::build::needs`) left out.
fn untracked_heap(build: &Build, text: &str) -> (Vec<(&'static str, u64)>, Vec<String>) {
    use everygraph_core::{Memory, MemorySource, Pages};
    use everygraph_format::container::Provenance;
    use everygraph_format::verify::{Depth, verify};
    use everygraph_ingest::build::{BuildOptions, GraphOptions, Sample, Silent, needs};
    use everygraph_ingest::hooks::{BUILD_TUNING, build_tuned};
    use everygraph_ingest::text::{TextOptions, TextReader};

    let threads = NonZeroUsize::new(build.threads).unwrap();
    counting::scope(threads, || {
        let scratch = Files::new(
            std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
                .join(format!("heap-{}-reservations", std::process::id())),
        );
        let text_options = TextOptions {
            weight: build.weight.then(|| "3".to_owned()),
            time: build
                .time
                .then(|| (3 + usize::from(build.weight)).to_string()),
            ..TextOptions::default()
        };
        let source = MemorySource::new(text.as_bytes());
        let reader = match build.chunk {
            0 => TextReader::open_within(source, &text_options, &Memory::unlimited()),
            chunk => everygraph_ingest::hooks::open_with_chunk(source, &text_options, chunk),
        }
        .unwrap();
        let graph = GraphOptions {
            directed: build.directed,
            duplicates: build.duplicates,
            ..GraphOptions::default()
        };
        let options = BuildOptions::new(graph, threads);
        let tuning = everygraph_ingest::hooks::BuildTuning {
            resident_items: build.resident_items,
            transpose_block: build.transpose_block,
            cache_rows: build.cache_rows,
            ..BUILD_TUNING
        };
        let needs = needs(
            &Sample::within(&reader, &Memory::unlimited(), &Silent)
                .unwrap()
                .unwrap(),
            &options,
            u64::MAX,
            Pages::HEAP.rounding(),
        );
        // The least of the plan: its largest stage, each holder at its least.
        let least = needs
            .stages
            .iter()
            .map(|s| s.needs.iter().map(|n| n.least).sum::<u64>())
            .max()
            .unwrap();
        let ledger = std::sync::Arc::new(ledger::Ledger::new(build.ledger, Pages::HEAP, None));
        let memory = Memory::from(ledger.clone());
        let sink = MemorySource::new(Vec::with_capacity(32 << 20));
        counting::start();
        let built =
            build_tuned(&reader, &options, &memory, &scratch, sink, &Silent, &tuning).unwrap();
        let (sink, _) = built.commit(Provenance::default()).unwrap();
        let mut phases = counting::untracked_by_phase();
        // The file, read back as `verify --deep` reads it.
        let checking = Memory::from(std::sync::Arc::new(ledger::Ledger::new(
            None,
            Pages::HEAP,
            None,
        )));
        counting::start();
        let checked = verify(&sink, Depth::Deep, &checking).unwrap();
        phases.extend(counting::untracked_by_phase());
        assert!(checked.problems.is_empty(), "{checked:?}");
        drop(sink);
        let report = ledger.budget().report();
        let peak = |purpose: &str| {
            report
                .purposes
                .iter()
                .find(|p| p.purpose == purpose)
                .map_or(0, |p| p.peak)
        };
        let planned = ["text blocks in flight", "block digests"];
        let unplanned = (planned.iter().map(|p| peak(p)).sum::<u64>() > least)
            .then(|| format!("{planned:?} above the least of the plan, {least}"));
        (phases, unplanned.into_iter().collect())
    })
}

/// Every reservation of a build covers the heap it is for: in every phase, the heap the
/// build holds beyond its ledger stays within [`UNRESERVED`], over builds that reach
/// each sizing rule of the crate (text blocks, the dictionary, spills, the buckets, the
/// columns of an edge, the transposition, the statistics, the events) and the sizes of
/// the format's sections they hold; and so does `verify --deep` of the file built. A rule that reserves less than its buffer holds
/// shows here, at the sizes below, as the buffer's bytes beyond the ledger.
#[test]
fn every_reservation_of_a_build_covers_its_heap() {
    let _alone = alone();
    use everygraph_ingest::build::Duplicates::{Collapse, Events, Sum};

    if cfg!(miri) {
        return;
    }
    let plain = Build {
        text: false,
        hubs: false,
        weight: false,
        time: false,
        directed: false,
        duplicates: Events,
        threads: 4,
        resident_items: u64::MAX,
        transpose_block: 1 << 18,
        cache_rows: true,
        chunk: 0,
        ledger: None,
        repeats: 1,
    };
    let builds = [
        plain,
        Build {
            text: true,
            chunk: 64 << 10,
            ..plain
        },
        // Four stored columns through the transposition, a block of out-lists in flight
        // for each of four threads.
        Build {
            weight: true,
            time: true,
            directed: true,
            duplicates: Sum,
            transpose_block: 1 << 10,
            ..plain
        },
        Build {
            directed: true,
            cache_rows: false,
            ..plain
        },
        Build {
            text: true,
            directed: true,
            threads: 2,
            resident_items: ROWS / 5,
            ..plain
        },
        Build {
            hubs: true,
            weight: true,
            time: true,
            duplicates: Sum,
            threads: 1,
            ..plain
        },
        Build {
            time: true,
            directed: true,
            duplicates: Sum,
            resident_items: ROWS / 4,
            ..plain
        },
        Build {
            weight: true,
            directed: true,
            resident_items: ROWS * 3 / 10,
            cache_rows: false,
            ..plain
        },
        Build {
            hubs: true,
            directed: true,
            duplicates: Collapse,
            transpose_block: 1 << 10,
            threads: 3,
            ..plain
        },
        // About 800 buckets in rounds of a few hundred: the directory, and in the lists of
        // a round an entry each.
        Build {
            threads: 1,
            ledger: Some(30_000_000),
            repeats: 8,
            ..plain
        },
    ];
    let mut failures = Vec::new();
    for build in builds {
        let text = edge_list(&build);
        let (phases, unplanned) = untracked_heap(&build, &text);
        #[expect(clippy::print_stderr, reason = "the bytes are the test's report")]
        {
            eprintln!("{build:?}: beyond the ledger by phase {phases:?}");
        }
        // Neither a weight nor a time, whose metadata is most of the unreserved vectors:
        // the bucket directory alone would pass this.
        let most = match build.ledger {
            Some(_) => UNRESERVED / 2,
            None => UNRESERVED,
        };
        failures.extend(
            phases
                .iter()
                .filter(|p| p.1 > most)
                .map(|p| format!("{build:?}: {} B beyond the ledger in {:?}", p.1, p.0)),
        );
        failures.extend(unplanned.into_iter().map(|u| format!("{build:?}: {u}")));
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// The transposition holds no heap beyond its ledger where the ledger holds fewer blocks
/// of out-lists in flight than it has threads: the in-adjacency of a directed graph with
/// a weight and a time, added on 4 threads in blocks of 65,536 entries, in ledgers from
/// its peak with no limit down, an eighth of it at a time, to the first that is refused,
/// then from the least that holds it up, 48 KiB at a time.
#[test]
fn the_transposition_in_a_small_ledger_holds_no_heap_beyond_it() {
    let _alone = alone();
    use everygraph_core::{Memory, MemorySource, Pages};
    use everygraph_format::container::Provenance;
    use everygraph_ingest::build::{BuildError, BuildOptions, GraphOptions, Silent};
    use everygraph_ingest::hooks::{BUILD_TUNING, add_tuned, build_tuned};
    use everygraph_ingest::text::{TextOptions, TextReader};

    if cfg!(miri) {
        return;
    }
    let case = Build {
        text: false,
        hubs: false,
        weight: true,
        time: true,
        directed: true,
        duplicates: everygraph_ingest::build::Duplicates::Sum,
        threads: 4,
        resident_items: u64::MAX,
        transpose_block: 1 << 16,
        cache_rows: true,
        chunk: 0,
        ledger: None,
        repeats: 1,
    };
    let text = edge_list(&case);
    let threads = NonZeroUsize::new(case.threads).unwrap();
    let tuning = everygraph_ingest::hooks::BuildTuning {
        transpose_block: case.transpose_block,
        ..BUILD_TUNING
    };
    let scratch = Files::new(
        std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("heap-{}-transposition", std::process::id())),
    );
    let without = scope(|| {
        let text_options = TextOptions {
            weight: Some("3".into()),
            time: Some("4".into()),
            ..TextOptions::default()
        };
        let reader = TextReader::open_within(
            MemorySource::new(text.as_bytes()),
            &text_options,
            &Memory::unlimited(),
        )
        .unwrap();
        let graph = GraphOptions {
            directed: true,
            duplicates: case.duplicates,
            ..GraphOptions::default()
        };
        let mut options = BuildOptions::new(graph, threads);
        options.in_adjacency = false;
        let sink = MemorySource::new(Vec::new());
        let memory = Memory::unlimited();
        let built = build_tuned(&reader, &options, &memory, &scratch, sink, &Silent, &tuning);
        built
            .unwrap()
            .commit(Provenance::default())
            .unwrap()
            .0
            .into_inner()
    });
    let add = |limit: Option<u64>| {
        counting::scope(threads, || {
            let ledger = std::sync::Arc::new(ledger::Ledger::new(limit, Pages::HEAP, None));
            let memory = Memory::from(ledger.clone());
            // Room for the file with its in-adjacency: the sink does not grow.
            let mut bytes = Vec::with_capacity(4 * without.len());
            bytes.extend_from_slice(&without);
            counting::start();
            let added = add_tuned(
                MemorySource::new(bytes),
                &memory,
                &scratch,
                threads,
                &Silent,
                &tuning,
            );
            let phases = counting::untracked_by_phase();
            (added.map(|_| ()), ledger.budget().peak(), phases)
        })
    };
    // Whether a ledger of `limit` holds the transposition: then with no heap beyond it.
    let holds = |limit: u64| {
        let (added, _, phases) = add(Some(limit));
        match added {
            Ok(()) => {}
            Err(BuildError::Budget(_)) => return false,
            Err(e) => panic!("{e}"),
        }
        for (phase, beyond) in phases {
            assert!(
                beyond <= UNRESERVED,
                "a ledger of {limit}: {beyond} B beyond it in {phase}"
            );
        }
        true
    };
    let (added, peak, _) = add(None);
    added.unwrap();
    let (mut refused, mut held) = (0, peak);
    for eighths in (1..8).rev() {
        let limit = peak / 8 * eighths;
        if !holds(limit) {
            refused = limit;
            break;
        }
        held = limit;
    }
    assert!(held <= peak / 8 * 6, "the least ledger is {held} of {peak}");
    // The least ledger that holds it, then every 48 KiB above it for 1.5 MiB: the
    // ledgers in which the cut fits only with fewer blocks in flight than threads.
    while held - refused > 32 << 10 {
        let limit = refused + (held - refused) / 2;
        if holds(limit) {
            held = limit;
        } else {
            refused = limit;
        }
    }
    for step in 1..=32 {
        assert!(holds(held + step * (48 << 10)), "{step} steps above {held}");
    }
}

/// A build at the least its cut names holds no heap beyond its ledger: the plan of what it
/// counted (`everygraph_ingest::build::Cut::needs`, with the mapped rows kept where they
/// fit) is the least ledger in which each of its stages from the counting on holds no more,
/// and at that ledger the heap the build holds beyond what it reserved stays within
/// [`UNRESERVED`] in every phase, while one byte less is refused at the cut. Where the
/// build needs more before its cut (the dictionary), the ledger is the smallest from there
/// that reaches the cut. Directed builds leave out the in-adjacency, whose transposition
/// makes a cut of its own.
#[test]
fn a_build_at_the_least_of_its_cut_holds_no_heap_beyond_its_ledger() {
    let _alone = alone();
    use everygraph_core::{InsufficientBudget, Memory, MemorySource, Pages};
    use everygraph_format::container::Provenance;
    use everygraph_ingest::build::{
        BuildError, BuildOptions, Cut, GraphOptions, MappedRows, Progress, Resources, build,
    };
    use everygraph_ingest::ids::KeyKind;
    use everygraph_ingest::text::{TextOptions, TextReader};

    /// The least ledger of the build at its cut, and whether that fits `ledger`.
    struct Least {
        ledger: u64,
        threads: usize,
        least: std::sync::OnceLock<u64>,
    }

    impl Progress for Least {
        fn checkpoint(&self, cut: &Cut<'_>) -> Result<(Resources, MappedRows), BuildError> {
            let with = |ledger: u64, rows| {
                let needs = cut.needs(self.threads, ledger, rows);
                needs.stages[1..]
                    .iter()
                    .all(|s| s.needs.iter().map(|n| n.least).sum::<u64>() <= ledger)
            };
            let rows = |ledger| {
                [MappedRows::Keep, MappedRows::GiveBack]
                    .into_iter()
                    .find(|&rows| with(ledger, rows))
            };
            let (mut low, mut high) = (0_u64, 1_u64 << 40);
            while high - low > 1 {
                let mid = low + (high - low) / 2;
                if rows(mid).is_some() {
                    high = mid;
                } else {
                    low = mid;
                }
            }
            let _ = self.least.set(high);
            let rows =
                rows(self.ledger).ok_or(InsufficientBudget::new("ingest", high, self.ledger))?;
            Ok((cut.resources(), rows))
        }
    }

    if cfg!(miri) {
        return;
    }
    // The sets of identifiers: one, of the two ends, or of the 7 types that the rows give.
    for (text_keys, types, directed, threads) in [
        (false, 1, false, 1),
        (true, 1, true, 4),
        (false, 1, true, 2),
        (false, 2, true, 2),
        (false, 7, true, 2),
        (true, 7, false, 4),
    ] {
        let build_case = Build {
            text: text_keys,
            hubs: true,
            weight: false,
            time: false,
            directed,
            duplicates: everygraph_ingest::build::Duplicates::Events,
            threads,
            resident_items: u64::MAX,
            transpose_block: 1 << 18,
            cache_rows: true,
            chunk: 0,
            ledger: None,
            repeats: 1,
        };
        let mut text = edge_list(&build_case);
        if types > 2 {
            let mut typed = String::from("source_type source target_type target\n");
            for (row, line) in text.lines().enumerate() {
                let (source, target) = line.split_once(' ').unwrap();
                let (of_source, of_target) = (row % types, splitmix(row as u64) % 7);
                typed += &format!("type_{of_source} {source} type_{of_target} {target}\n");
            }
            text = typed;
        }
        let pool = NonZeroUsize::new(threads).unwrap();
        let read = TextOptions {
            node_types: (types == 2).then(|| ["user", "film"].map(str::to_owned)),
            ..TextOptions::default()
        };
        let run = |ledger: Option<u64>| {
            counting::scope(pool, || {
                let reader = TextReader::open_within(
                    MemorySource::new(text.as_bytes()),
                    &read,
                    &Memory::unlimited(),
                )
                .unwrap();
                let graph = GraphOptions {
                    directed,
                    ..GraphOptions::default()
                };
                let mut options = BuildOptions::new(graph, pool);
                options.in_adjacency = false;
                if text_keys {
                    options.ids.kind = Some(KeyKind::Bytes);
                }
                let budget = std::sync::Arc::new(ledger::Ledger::new(ledger, Pages::HEAP, None));
                let memory = Memory::from(budget);
                let least = Least {
                    ledger: ledger.unwrap_or(u64::MAX),
                    threads,
                    least: std::sync::OnceLock::new(),
                };
                let scratch = Files::new(
                    std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
                        .join(format!("heap-{}-cut", std::process::id())),
                );
                let sink = MemorySource::new(Vec::with_capacity(32 << 20));
                counting::start();
                let built = build(&reader, &options, &memory, &scratch, sink, &least)
                    .and_then(|u| u.commit(Provenance::default()));
                (
                    built.map(|_| ()).map_err(|e| e.to_string()),
                    counting::untracked_by_phase(),
                    least.least.get().copied(),
                )
            })
        };
        let (_, _, least) = run(None);
        let least = least.expect("the build reached its cut");
        // The smallest ledger from there that holds what the build holds before its cut.
        let mut ledger = least;
        let (done, phases) = loop {
            match run(Some(ledger)) {
                (done, phases, Some(_)) => break (done, phases),
                (_, _, None) => ledger += 1 << 16,
            }
        };
        assert!(
            done.is_ok(),
            "{text_keys} {types} {directed} {threads}: not done at {ledger}, least {least}: {done:?}"
        );
        for (phase, beyond) in phases {
            assert!(
                beyond <= UNRESERVED,
                "{text_keys} {types} {directed} {threads}: {beyond} B beyond the ledger in {phase}"
            );
        }
        if ledger == least {
            let (refused, _, _) = run(Some(least - 1));
            assert!(
                refused.is_err(),
                "{text_keys} {types} {directed} {threads}: done below the least {least}"
            );
        }
    }
}
