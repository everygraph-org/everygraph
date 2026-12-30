// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The identifier dictionary: its build, opening, check, prefix index and renumbering.

use std::collections::BTreeMap;
use std::num::NonZeroUsize;

use everygraph_core::widen;
use everygraph_core::{Budget, ByteSource, Pages, Rounding};
use everygraph_ingest::ids::{
    Batches, BuildOptions, DictionaryError, IdColumnType, IdOrder, KeySource, Keys, MAX_KEY_BYTES,
    MemoryScratch, Set, build_set,
};

use crate::counting::peak_of;
use crate::support::dictionary::{
    Files, Sealed, Synthetic, binary20, hex, one, short, sparse_int, splitmix, url,
};
use crate::{alone, counting, ledger, scope};

struct Case {
    name: &'static str,
    column: IdColumnType,
    make: fn(u64, &mut Vec<u8>) -> Option<u64>,
    n: u64,
    budget: u64,
    order: IdOrder,
}

/// Builds `case` and returns (heap peak above the start, ledger peak).
fn measure(case: &Case) -> (u64, u64) {
    let scratch = Files::new(
        std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
            "everygraph-heap-{}-{}",
            std::process::id(),
            case.name
        )),
    );
    let ledger = Budget::new(case.budget);
    let source = Synthetic {
        column: case.column,
        n: case.n,
        stream: case.n + case.n / 2,
        make: case.make,
    };
    let options = BuildOptions::default().with_order(case.order);
    let start = counting::start();
    let built = build_set(&source, &options, &ledger, &scratch).unwrap();
    let heap = counting::peak() - start;
    assert!(!built.set.is_empty());
    drop(built);
    drop(scratch);
    (u64::try_from(heap).unwrap(), ledger.peak())
}

fn check(cases: &[Case]) {
    for case in cases {
        let (heap, ledger) = measure(case);
        #[expect(clippy::print_stderr, reason = "the ratios are the test's report")]
        {
            eprintln!(
                "{}: heap peak {heap} B, ledger peak {ledger} B, budget {} B: heap/budget {:.3}, heap/ledger {:.3}",
                case.name,
                case.budget,
                heap as f64 / case.budget as f64,
                heap as f64 / ledger.max(1) as f64
            );
        }
        assert!(
            heap <= case.budget,
            "{}: heap {heap} above the budget {}",
            case.name,
            case.budget
        );
    }
}

fn cases(scale: u64) -> Vec<Case> {
    let utf8 = IdColumnType::Utf8;
    vec![
        Case {
            name: "short-sorted",
            column: utf8,
            make: short,
            n: 600_000 * scale,
            budget: (16 << 20) * scale,
            order: IdOrder::SortedKey,
        },
        Case {
            name: "short-first",
            column: utf8,
            make: short,
            n: 600_000 * scale,
            budget: (16 << 20) * scale,
            order: IdOrder::FirstAppearance,
        },
        Case {
            name: "hex",
            column: utf8,
            make: hex,
            n: 400_000 * scale,
            budget: (16 << 20) * scale,
            order: IdOrder::Natural,
        },
        Case {
            name: "url",
            column: utf8,
            make: url,
            n: 300_000 * scale,
            budget: (16 << 20) * scale,
            order: IdOrder::Natural,
        },
        Case {
            name: "binary20",
            column: IdColumnType::FixedBinary { width: 20 },
            make: binary20,
            n: 500_000 * scale,
            budget: (16 << 20) * scale,
            order: IdOrder::Natural,
        },
        Case {
            name: "sparse-int",
            column: IdColumnType::UInt { bits: 64 },
            make: sparse_int,
            n: 500_000 * scale,
            budget: (16 << 20) * scale,
            order: IdOrder::Natural,
        },
    ]
}

#[test]
fn the_heap_stays_within_the_budget() {
    let _alone = alone();
    scope(|| {
        if cfg!(miri) {
            // Miri checks the allocator's `unsafe`, on a few hundred keys.
            let mut tiny = cases(1);
            tiny.truncate(2);
            for c in &mut tiny {
                c.n = 300;
            }
            check(&tiny);
        } else {
            check(&cases(1));
        }
    });
}

/// Large sizes: 15.5 M short keys under 256 MiB, and the others scaled alike.
#[test]
#[ignore = "minutes in a release build: cargo test --release -p everygraph-ingest --test heap_peak -- --ignored"]
fn the_heap_stays_within_the_budget_at_large_sizes() {
    let _alone = alone();
    scope(|| {
        check(&cases(16));
    });
}

/// Keys of 1 to 65,537 bytes, slices of one random text made before the measurement,
/// so that the source allocates nothing: one of [`MAX_KEY_BYTES`], and the longest one
/// byte above it, an invalid row.
struct Long {
    text: Vec<u8>,
    n: u64,
}

impl Long {
    fn new(n: u64) -> Self {
        let text = (0..2 * widen(MAX_KEY_BYTES + 1))
            .map(|i| splitmix(i).to_le_bytes()[0])
            .collect();
        Self { text, n }
    }
}

impl KeySource for Long {
    fn column(&self) -> IdColumnType {
        IdColumnType::Binary
    }
    fn chunks(&self) -> usize {
        usize::try_from(self.n.div_ceil(64)).unwrap()
    }
    fn read_chunk(&self, chunk: usize, f: &mut Batches<'_>) -> Result<(), DictionaryError> {
        let start = widen(chunk) * 64;
        let longest = widen(MAX_KEY_BYTES + 1);
        for j in start..(start + 64).min(self.n + self.n / 2) {
            let i = if j == 0 { 0 } else { splitmix(j) % self.n };
            let at = usize::try_from(splitmix(2 * i) % longest).unwrap();
            // Key 0, in the first row, is of the longest length allowed.
            let len = match i {
                0 => MAX_KEY_BYTES,
                _ => usize::try_from(1 + splitmix(2 * i + 1) % longest).unwrap(),
            };
            f(j, &[one(&self.text[at..at + len], &len)])?;
        }
        Ok(())
    }
}

/// `n` keys of `width` bytes, each once.
struct Each {
    n: u64,
    width: usize,
}

impl KeySource for Each {
    fn column(&self) -> IdColumnType {
        IdColumnType::Utf8
    }
    fn chunks(&self) -> usize {
        usize::try_from(self.n.div_ceil(1 << 14)).unwrap()
    }
    fn read_chunk(&self, chunk: usize, f: &mut Batches<'_>) -> Result<(), DictionaryError> {
        let start = widen(chunk) << 14;
        for i in start..(start + (1 << 14)).min(self.n) {
            let key = format!("u{i:0>digits$}", digits = self.width - 1);
            f(i, &[one(key.as_bytes(), &key.len())])?;
        }
        Ok(())
    }
}

/// The largest pages of a system that Everygraph runs on: a block of 128 KiB or more holds
/// whole ones.
fn large_pages() -> Rounding {
    Rounding {
        from: 128 << 10,
        page: 64 << 10,
    }
}

/// Builds the dictionary of `source` under a counting ledger of `budget` bytes in
/// [`large_pages`] (the kind detected), searches it by prefix, looks every key of the input
/// up and checks it as `verify --deep` does; then renumbers it, each id to the one after
/// it, and checks the result: returns the heap held beyond the ledger, by phase.
fn untracked_in_dictionary(source: &dyn KeySource, budget: u64) -> Vec<(&'static str, u64)> {
    let scratch = Files::new(
        std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("heap-{}-dictionary", std::process::id())),
    );
    let ledger = ledger::Ledger::new(Some(budget), Pages::HEAP.with_rounding(large_pages), None);
    let options = BuildOptions::default();
    counting::start();
    let built = build_set(source, &options, &ledger, &scratch).unwrap();
    let dict = built.set;
    assert!(!dict.is_empty());
    match dict.prefix_search(&[1], 4) {
        Ok(_) | Err(DictionaryError::Unsupported(_)) => {}
        Err(e) => panic!("{e}"),
    }
    for chunk in 0..source.chunks() {
        source
            .read_chunk(chunk, &mut |_, columns| {
                dict.lookup(columns[0].key(0))?;
                Ok(())
            })
            .unwrap();
    }
    dict.verify().unwrap();
    let mut phases = counting::untracked_by_phase();
    // The permutation is the caller's: it is made before the heap is measured again.
    let n = dict.len();
    let permutation: Vec<u32> = (0..n).map(|id| (id + 1) % n).collect();
    counting::start();
    let renumbered = dict.renumber(&permutation, &scratch, &ledger).unwrap();
    renumbered.verify().unwrap();
    phases.extend(counting::untracked_by_phase());
    drop((renumbered, dict));
    assert_eq!(ledger.budget().used(), 0);
    phases
}

/// Every reservation of a dictionary build covers its heap, its blocks as whole pages: the
/// heap held beyond the ledger stays within a few KiB at every allocation, in every phase,
/// on short keys (one more than 2^20 of them, spilled, for which the set of the ids that a
/// renumbering has seen is just above a whole page, and 2^17 of them, renumbered in one
/// range), on keys up to one byte above the longest allowed and on fixed-width keys; on
/// integers the bitmap holds, as bitmaps (from 0, kept), as tables (1,000 apart) and as one
/// table and one group a key (2^25 apart), both hashed from it; and so do the prefix index,
/// the look-ups, the check of every key and the renumbering that follow.
#[test]
fn every_reservation_of_a_dictionary_covers_its_heap() {
    let _alone = alone();
    /// The small vectors of the control flow: the runs and workers listed, the invalid
    /// keys kept as examples.
    const UNRESERVED: u64 = 32 << 10;
    /// The set of integers holds no vector of the control flow, and frees each block
    /// before it gives its bytes back: less than a group of it (8 KiB).
    const SET: (&str, u64) = ("id dictionary dense bitmap", 4 << 10);

    if cfg!(miri) {
        return;
    }
    let source = |column, n: u64, make| -> Box<dyn KeySource> {
        Box::new(Synthetic {
            column,
            n,
            stream: n + n / 2,
            make,
        })
    };
    let utf8 = IdColumnType::Utf8;
    let integers = |n, make| source(IdColumnType::UInt { bits: 64 }, n, make);
    let cases = [
        // Few enough to renumber in one range, whose records are mostly heads.
        ("few short", source(utf8, 1 << 17, short), 256 << 20),
        ("long", Box::new(Long::new(600)), 64 << 20),
        (
            "short",
            Box::new(Each {
                n: (1 << 20) + 1,
                width: 8,
            }),
            48 << 20,
        ),
        ("url", source(utf8, 200_000, url), 48 << 20),
        ("hex", source(utf8, 200_000, hex), 16 << 20),
        (
            "sparse-int",
            source(IdColumnType::UInt { bits: 64 }, 200_000, sparse_int),
            16 << 20,
        ),
        (
            "binary20",
            source(IdColumnType::FixedBinary { width: 20 }, 200_000, binary20),
            16 << 20,
        ),
        ("dense-int", integers(200_000, |i, _| Some(i)), 16 << 20),
        (
            "spread-int",
            integers(200_000, |i, _| Some(i * 1_000)),
            16 << 20,
        ),
        ("lone-int", integers(120, |i, _| Some(i << 25)), 16 << 20),
    ];
    let mut failures = Vec::new();
    for (name, source, budget) in cases {
        let phases = counting::in_pages(large_pages(), || {
            counting::scope(NonZeroUsize::new(4).unwrap(), || {
                untracked_in_dictionary(source.as_ref(), budget)
            })
        });
        #[expect(clippy::print_stderr, reason = "the bytes are the test's report")]
        {
            eprintln!("{name}: beyond the ledger by phase {phases:?}");
        }
        failures.extend(
            phases
                .iter()
                .filter(|p| p.1 > if p.0 == SET.0 { SET.1 } else { UNRESERVED })
                .map(|p| format!("{name}: {} B beyond the ledger in {:?}", p.1, p.0)),
        );
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// A task of each phase of a build reserves each of its blocks as whole pages: the one that
/// solves the hash function of the keys and sends them to a bucket, and the one that puts the
/// bucket in order. One thread builds from 2^14 + 1 keys, for one task of each phase, whose
/// blocks are all just above a whole page: one that is reserved as its bytes lacks near
/// 64 KiB. Short keys take the most while the function is solved, longer ones in the bucket.
#[test]
fn a_task_of_each_phase_reserves_its_blocks_as_pages() {
    let _alone = alone();
    /// The small vectors of the control flow.
    const UNRESERVED: u64 = 8 << 10;

    if cfg!(miri) {
        return;
    }
    let mut failures = Vec::new();
    for width in [12, 64] {
        let source = Each {
            n: (1 << 14) + 1,
            width,
        };
        let phases = counting::in_pages(large_pages(), || {
            counting::scope(NonZeroUsize::MIN, || {
                untracked_in_dictionary(&source, 256 << 20)
            })
        });
        let beyond = phases.iter().filter(|p| p.1 > UNRESERVED);
        failures.extend(beyond.map(|p| format!("{width}: {} B in {:?}", p.1, p.0)));
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// Opening a dictionary holds its part table inside its ledger: a dictionary of 2^16
/// parts, the most a header allows, is opened with at most 8 KiB beyond the ledger,
/// while its table of 2 MiB is read, and keeps reserved no more than an eighth above
/// what it keeps. Its sections are those of a built dictionary of one part, followed by
/// 65,535 empty parts.
#[test]
fn opening_a_dictionary_holds_its_part_table_inside_its_ledger() {
    let _alone = alone();
    use everygraph_core::{Memory, MemorySource};

    if cfg!(miri) {
        return;
    }
    let scratch = Files::new(
        std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("heap-{}-parts", std::process::id())),
    );
    let source = Synthetic {
        column: IdColumnType::Utf8,
        n: 3_000,
        stream: 3_000,
        make: short,
    };
    let ledger = Budget::new(64 << 20);
    let built = scope(|| build_set(&source, &BuildOptions::default(), &ledger, &scratch).unwrap());
    let mut sections: BTreeMap<&str, Vec<u8>> = built
        .set
        .sections()
        .map(|(name, s)| {
            let mut bytes = vec![0; usize::try_from(s.len()).unwrap()];
            s.read_at(0, &mut bytes).unwrap();
            (name, bytes)
        })
        .collect();
    drop(built);
    let u32_at = |b: &[u8], i: usize| u32::from_le_bytes(b[4 * i..4 * i + 4].try_into().unwrap());
    let (header, parts) = (&sections["ids.header"], &sections["ids.parts"]);
    assert_eq!((u32_at(header, 10), u32_at(header, 11)), (0, 1));
    // slot_base, n, slots, bucket_base, buckets, remap_base, seed, 0.
    let (n, slots, buckets) = (u32_at(parts, 1), u32_at(parts, 2), u32_at(parts, 4));
    let empty: Vec<u8> = [n, 0, 0, buckets, 0, slots - n, 0, 0]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    let mut table = parts.clone();
    for _ in 1..1 << 16 {
        table.extend_from_slice(&empty);
    }
    sections.insert("ids.parts", table);
    let header = sections.get_mut("ids.header").unwrap();
    header[40..44].copy_from_slice(&16_u32.to_le_bytes());
    header[44..48].copy_from_slice(&(1_u32 << 16).to_le_bytes());
    scope(|| {
        let ledger = std::sync::Arc::new(ledger::Ledger::new(None, Pages::HEAP, None));
        let memory = Memory::from(ledger.clone());
        let start = counting::start();
        let opened = Set::open(memory.accountant(), |name| {
            Ok(sections.get(name).map(|b| MemorySource::new(b.as_slice())))
        });
        let phases = counting::untracked_by_phase();
        let opened = opened.unwrap();
        assert_eq!(opened.len(), n);
        assert!(
            phases.iter().all(|p| p.1 <= 8 << 10),
            "beyond the ledger {phases:?}"
        );
        let (kept, reserved) = (counting::live() - start, ledger.budget().used());
        let kept = u64::try_from(kept).unwrap();
        assert!(
            reserved <= kept + kept / 8,
            "{reserved} B reserved to keep {kept}"
        );
    });
}

/// The dictionary of a graph with the most types of node, each with the longest name, is inside its
/// ledger, for each of its readers: the one that opens it, which takes and holds what is said
/// before, and the one that reads the types alone.
#[test]
fn the_sets_of_many_types_are_held_inside_the_ledger() {
    let _alone = alone();
    use everygraph_core::MemorySource;
    use everygraph_ingest::ids::Dictionary;

    if cfg!(miri) {
        return;
    }
    let memory = Budget::unlimited();
    let built = scope(|| {
        let source = Each { n: 1, width: 8 };
        build_set(&source, &BuildOptions::default(), &memory, &MemoryScratch).unwrap()
    });
    let bytes_of = |s: &MemorySource<Vec<u8>>| {
        let mut bytes = vec![0; usize::try_from(s.len()).unwrap()];
        s.read_at(0, &mut bytes).unwrap();
        bytes
    };
    let one: BTreeMap<_, _> = (built.set.sections())
        .map(|(name, s)| (name.trim_start_matches("ids."), bytes_of(s)))
        .collect();
    let mut sets = b"EGIDSETS".to_vec();
    sets.extend([1_u32, 16_384].into_iter().flat_map(u32::to_le_bytes));
    for at in 0..16_384_u64 {
        sets.extend([at, 1, 255].into_iter().flat_map(u64::to_le_bytes));
    }
    for at in 0..16_384 {
        sets.extend(format!("{at:0>255}").into_bytes());
    }
    // Each set has the sections of the one built.
    let section = |name: &str| {
        let part = name.trim_start_matches("ids.").split_once('.');
        let bytes = match part {
            Some((_, part)) => one.get(part),
            None => (name == "ids.sets").then_some(&sets),
        };
        Ok(bytes.map(|bytes| MemorySource::new(&bytes[..])))
    };
    // On one thread: another of the pool sleeps when it has no work, and on macOS its first sleep
    // allocates.
    counting::scope(NonZeroUsize::MIN, || {
        let new = || ledger::Ledger::new(None, Pages::HEAP, None);
        let checked = |ledger: &ledger::Ledger, start: isize| {
            assert_eq!(counting::untracked_by_phase(), []);
            let kept = u64::try_from(counting::live() - start).unwrap();
            assert_eq!(kept, ledger.budget().used());
        };
        let ledger = new();
        let start = counting::start();
        let types = Dictionary::types_of(&ledger, section).unwrap();
        checked(&ledger, start);
        assert_eq!(types.len(), 16_384);
        let (opening, heap) = counting::peak_of(|| Dictionary::opening(section).unwrap());
        assert!(heap < 1 << 10, "{heap} B to plan");
        let ledger = new();
        let start = counting::start();
        let dictionary = Dictionary::open(&ledger, section).unwrap();
        checked(&ledger, start);
        assert_eq!(dictionary.len(), 16_384);
        assert_eq!(opening, (ledger.budget().peak(), ledger.budget().used()));
    });
}

/// The distinct-key pass holds nothing in memory for a run it spilled: a run's index is
/// in the scratch with its records. One worker reads the same keys in a budget that
/// spills a few runs and in one that spills many, and holds the same heap beyond the
/// ledger in both.
#[test]
fn the_distinct_key_pass_holds_the_same_heap_however_many_runs_it_spills() {
    let _alone = alone();
    use everygraph_ingest::hooks::spilled_runs;
    use everygraph_ingest::ids::{Collector, KeyKind};

    if cfg!(miri) {
        return;
    }
    let source = Synthetic {
        column: IdColumnType::Utf8,
        n: 1 << 18,
        stream: 3 << 17,
        make: short,
    };
    let pass = |budget: u64| {
        let scratch = Files::new(
            std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
                .join(format!("heap-{}-runs", std::process::id())),
        );
        let ledger = ledger::Ledger::new(Some(budget), everygraph_core::Pages::HEAP, None);
        let (column, options) = (source.column, BuildOptions::default());
        counting::start();
        let collector =
            Collector::new(column, KeyKind::Bytes, &options, &ledger, &scratch).unwrap();
        for chunk in 0..source.chunks() {
            let mut worker = collector.worker().unwrap();
            let mut add = |position, columns: &[Keys<'_>]| {
                worker.add(position, columns[0].key(0)).map(|_| ())
            };
            source.read_chunk(chunk, &mut add).unwrap();
        }
        let distinct = collector.finish().unwrap();
        (
            spilled_runs(&distinct).unwrap(),
            counting::untracked_by_phase(),
        )
    };
    // A first pass makes what the thread allocates once.
    let ((few, held_few), (many, held_many)) = counting::scope(NonZeroUsize::MIN, || {
        pass(2 << 20);
        (pass(2 << 20), pass(500 << 10))
    });
    assert!(few < 32 && many > 6 * few, "{few} and {many} runs");
    if usize::BITS == 64 {
        assert_eq!(held_many, held_few, "{few} and {many} runs");
    }
    // On 32 bits a pass of any number of runs may hold a KiB of its own (1,180 bytes): less
    // than a place of 8 bytes for each run more.
    let most = 8 * (many - few);
    for ((phase, few), (_, many)) in held_few.iter().zip(&held_many) {
        assert!(
            many.saturating_sub(*few) < most,
            "{phase}: {few}, then {many} bytes"
        );
    }
}

/// `Dictionary::verify` reserves a buffer of the longest key for each thread before it
/// reads a key: in a budget that holds one buffer and not four, a check on four threads
/// is refused before any buffer is allocated.
#[test]
fn a_check_of_a_dictionary_reserves_its_buffers_before_it_reads_a_key() {
    let _alone = alone();
    use everygraph_core::{MemoryAccountant, MemoryKind};

    if cfg!(miri) {
        return;
    }
    let scratch = Files::new(
        std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("heap-{}-check", std::process::id())),
    );
    // Four ranges of ids at least, keys of up to 64 KiB.
    let source = Synthetic {
        column: IdColumnType::Utf8,
        n: 100_000,
        stream: 100_000,
        make: short,
    };
    let ledger = ledger::Ledger::new(Some(64 << 20), everygraph_core::Pages::HEAP, None);
    let built = scope(|| build_set(&source, &BuildOptions::default(), &ledger, &scratch).unwrap());
    let room = widen(MAX_KEY_BYTES) * 3 / 2;
    ledger
        .try_reserve(
            "all but one buffer",
            MemoryKind::Anonymous,
            ledger.available() - room,
        )
        .unwrap();
    let (checked, held) = counting::scope(NonZeroUsize::new(4).unwrap(), || {
        peak_of(|| built.set.verify())
    });
    assert!(
        matches!(checked, Err(DictionaryError::Budget(_))),
        "{checked:?}"
    );
    assert!(held < 4 << 10, "the check took {held} bytes");
}

/// `Dictionary::verify` holds no heap beyond its ledger that grows with its ids: a check
/// of 2^22 ids, 256 ranges of 2^14, holds what one of 2^16 holds, within 1 KiB. It fails
/// when the check keeps 5 bytes or more for each range: over 1 KiB for 252 ranges more.
#[test]
fn a_check_of_a_dictionary_holds_no_heap_per_range() {
    let _alone = alone();
    if cfg!(miri) {
        return;
    }
    let scratch = Files::new(
        std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("heap-{}-ranges", std::process::id())),
    );
    let ledger = ledger::Ledger::new(Some(1 << 30), everygraph_core::Pages::HEAP, None);
    let untracked = |n: u64| {
        let source = Synthetic {
            column: IdColumnType::Utf8,
            n,
            stream: n,
            make: short,
        };
        let built =
            scope(|| build_set(&source, &BuildOptions::default(), &ledger, &scratch).unwrap());
        scope(|| {
            counting::start();
            built.set.verify().unwrap();
            counting::untracked_by_phase()
                .iter()
                .map(|p| p.1)
                .max()
                .unwrap_or(0)
        })
    };
    let (few, many) = (untracked(1 << 16), untracked(1 << 22));
    assert!(
        many <= few + (1 << 10),
        "{few} B for 2^16 ids, {many} B for 2^22"
    );
}

/// Opens the sections of `built` again with a fresh ledger, then builds the prefix
/// index alone: returns (the heap it allocated at its peak, what it reserved at its
/// peak). The keys are read from the scratch files, not from the heap.
fn prefix_index_peaks(built: &Set<'_, Sealed>, prefix: &[u8], budget: u64) -> (u64, u64) {
    let sections: BTreeMap<&str, &Sealed> = built.sections().collect();
    let ledger = Budget::new(budget);
    let dict = Set::open(&ledger, |name| Ok(sections.get(name).copied())).unwrap();
    let opened = ledger.used();
    let table = sections.get("ids.parts").map_or(0, ByteSource::len);
    assert_eq!(
        ledger.peak(),
        opened + table,
        "opening reserves what it keeps and, while it reads it, its part table"
    );
    let start = counting::start();
    let found = dict.prefix_search(prefix, 100).unwrap();
    let heap = counting::peak() - start;
    assert!(!found.is_empty());
    for id in found {
        let mut key = Vec::new();
        dict.normalized_key(id, &mut key).unwrap();
        assert!(key.starts_with(prefix), "{key:?}");
    }
    (u64::try_from(heap).unwrap(), ledger.peak() - opened)
}

/// The prefix index reserves every byte it allocates before it allocates it, and not
/// much more: its keys and their spans while it sorts them, then what it keeps, each at
/// its exact size.
#[test]
fn the_prefix_index_reserves_what_it_holds() {
    let _alone = alone();
    scope(|| {
        let n = if cfg!(miri) { 300 } else { 300_000 };
        type Make = fn(u64, &mut Vec<u8>) -> Option<u64>;
        let kinds: [(&str, IdColumnType, Make, &[u8]); 3] = [
            ("short", IdColumnType::Utf8, short, b"u12"),
            (
                "url",
                IdColumnType::Utf8,
                url,
                b"https://www.example-social-network.com/profiles/user-12",
            ),
            (
                "binary20",
                IdColumnType::FixedBinary { width: 20 },
                binary20,
                b"",
            ),
        ];
        for (name, column, make, prefix) in kinds {
            let scratch = Files::new(
                std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
                    .join(format!("heap-{}-prefix-{name}", std::process::id())),
            );
            let source = Synthetic {
                column,
                n,
                stream: n + n / 2,
                make,
            };
            let ledger = Budget::new(1 << 30);
            let built = build_set(&source, &BuildOptions::default(), &ledger, &scratch).unwrap();
            let (heap, reserved) = prefix_index_peaks(&built.set, prefix, 1 << 30);
            #[expect(clippy::print_stderr, reason = "the ratio is the test's report")]
            {
                eprintln!(
                    "{name}: prefix index heap peak {heap} B, reserved {reserved} B ({:.3})",
                    reserved as f64 / heap as f64
                );
            }
            // Unreserved: the result list, a few hundred bytes here.
            assert!(
                heap <= reserved + (4 << 10),
                "{name}: heap {heap} above its reservation {reserved}"
            );
            assert!(
                reserved <= heap + heap / 4,
                "{name}: reserved {reserved} for a heap of {heap}"
            );
        }
    });
}

/// More text keys than one 1 GiB allocation of 16-byte spans holds (2^26), built and
/// searched by prefix within one 4 GiB budget, and the prefix index alone within its
/// reservation. Before the segment rule, the prefix index refused them.
#[test]
#[ignore = "minutes, about 5 GB and 8 GB of scratch: cargo test --release -p everygraph-ingest --test heap_peak -- --ignored above_2_26"]
fn a_dictionary_above_2_26_keys_builds_and_searches_by_prefix() {
    let _alone = alone();
    scope(|| {
        let scratch = Files::new(
            std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
                .join(format!("heap-{}-above-2-26", std::process::id())),
        );
        let budget = 4_u64 << 30;
        let ledger = Budget::new(budget);
        let n = 96_000_000;
        let source = Synthetic {
            column: IdColumnType::Utf8,
            n,
            stream: 2 * n,
            make: short,
        };
        let start = counting::start();
        let built = build_set(&source, &BuildOptions::default(), &ledger, &scratch).unwrap();
        let dict = built.set;
        assert!(dict.len() > 1 << 26, "{} keys", dict.len());
        // `u1234567` and `u12345670`..`u12345679` are below `n`; most of them were drawn.
        let prefix = b"u1234567";
        assert!(dict.prefix_search(prefix, 100).unwrap().len() > 1);
        let heap = u64::try_from(counting::peak() - start).unwrap();
        let (index_heap, index_reserved) = prefix_index_peaks(&dict, prefix, budget);
        #[expect(clippy::print_stderr, reason = "the peaks are the test's report")]
        {
            eprintln!(
                "{} keys: build and index heap peak {heap} B, ledger peak {} B, budget {budget} B; \
                 index alone: heap peak {index_heap} B, reserved {index_reserved} B",
                dict.len(),
                ledger.peak()
            );
        }
        assert!(heap <= budget, "heap {heap} above the budget {budget}");
        assert!(index_heap <= index_reserved + (4 << 10));
    });
}
