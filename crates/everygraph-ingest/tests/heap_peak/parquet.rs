// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The Parquet reader.

use crate::counting::peak_of;
use crate::support::dictionary::splitmix;
use crate::zstd::{huffman_overrun, matches, zero_runs, zstd_frame};
use crate::{alone, counting, ledger, scope, support};

/// Parquet files whose headers declare sizes far above their length: the
/// reader refuses them before it allocates anything of the declared size.
#[test]
fn parquet_sizes_a_file_declares_are_not_allocated() {
    let _alone = alone();
    use everygraph_core::{Memory, MemorySource};
    use everygraph_ingest::parquet::{ParquetError, ParquetOptions, ParquetTable};
    use support::parquet::Crafted;

    if cfg!(miri) {
        return;
    }
    scope(|| {
        let file = Crafted::of(&(0..100).collect::<Vec<i64>>());
        let mut hostile = vec![
            Crafted {
                dictionary: Some((vec![0; 16], i32::MAX)),
                ..file.clone()
            },
            Crafted {
                declared_groups: Some(1 << 40),
                ..file.clone()
            },
        ];
        for codec in [0, 1, 2, 6] {
            hostile.push(Crafted {
                codec,
                declared_uncompressed: i32::MAX,
                ..file.clone()
            });
        }
        let options = ParquetOptions::default();
        for crafted in hostile {
            let bytes = crafted.bytes();
            let mut result = None;
            let ((), peak) = peak_of(|| {
                let files = vec![MemorySource::new(bytes)];
                let opened = ParquetTable::open(files, &options, &Memory::unlimited());
                result = Some(matches!(opened, Err(ParquetError::InvalidInput(_))));
            });
            assert_eq!(result, Some(true), "{crafted:?}");
            // Each declares 2 GiB or more; threads of the pool that first take part hold a
            // little.
            assert!(peak < 1 << 20, "{crafted:?}: {peak} bytes");
        }
    });
}

/// The heap of Parquet reads against their ledger, at every allocation: what the reader
/// holds beyond what it reserved stays below a few kilobytes (the parallel facade's
/// vectors, the counts it returns), for tables of strings and numbers, in every codec
/// and both page versions, for UUIDs, which are held as text, for a column whose dictionary
/// overflows into plain pages of more than 1 MiB, and for the files of production writers
/// (`tests/parquet/`). What a block is read in is reserved once, before the first
/// (`BlockSizes::memory`).
#[test]
fn the_heap_of_a_parquet_read_stays_within_its_ledger() {
    let _alone = alone();
    /// What a read may hold without a reservation: 2.4 KiB at most in these reads.
    const UNRESERVED: u64 = 8 << 10;

    use std::path::Path;

    use everygraph_core::{Memory, MemorySource, Pages};
    use everygraph_ingest::parquet::{ParquetOptions, ParquetTable};
    use everygraph_ingest::text::OnInvalid;
    use parquet::basic::Compression;
    use support::parquet::{Ids, Table, TimeType, Writing, gzip, read_blocks};

    if cfg!(miri) {
        return;
    }
    scope(|| {
        let n = 50_000_u64;
        let key = |i: u64| Some(format!("node-{}", splitmix(i) % 20_000).into_bytes());
        let strings = Table {
            ids: Ids::Strings(
                (0..n).map(|i| key(2 * i)).collect(),
                (0..n).map(|i| key(2 * i + 1)).collect(),
            ),
            weight: Some((0..n).map(|i| (i % 13 != 0).then_some(i as f64)).collect()),
            time: Some((
                TimeType::Nanos,
                (0..n)
                    .map(|i| Some(i.cast_signed() * 1_000_000_007))
                    .collect(),
            )),
            types: Some([3_u64, 5].map(|letters| {
                let name = |i| {
                    Some(vec![
                        if i % letters == 0 { b'a' } else { b'b' };
                        1 + (i % 50) as usize
                    ])
                };
                (0..n).map(name).collect()
            })),
            optional: true,
        };
        let numbers = Table {
            ids: Ids::Int64(
                (0..n)
                    .map(|i| Some((splitmix(i) % 1_000_000).cast_signed()))
                    .collect(),
                (0..n).map(|i| Some(i.cast_signed())).collect(),
            ),
            weight: None,
            time: None,
            types: None,
            optional: false,
        };
        // Each is written out as text, of 36 bytes, in a step and in a dictionary.
        let uuid = |i: u64| Some(u128::from(splitmix(i % 3_000)) << 64 | u128::from(i % 3_000));
        let uuids = Table {
            ids: Ids::Uuids(
                (0..n).map(|i| uuid(2 * i)).collect(),
                (0..n).map(|i| uuid(2 * i + 1)).collect(),
            ),
            weight: None,
            time: None,
            types: None,
            optional: false,
        };
        let mut files = Vec::new();
        for (table, delta) in [
            (&strings, false),
            (&strings, true),
            (&uuids, false),
            (&uuids, true),
            (&numbers, true),
            (&numbers, false),
        ] {
            for (compression, v2, dictionary) in [
                (Compression::UNCOMPRESSED, false, true),
                (Compression::SNAPPY, true, false),
                (gzip(), false, false),
                (Compression::SNAPPY, false, true),
            ] {
                let writing = Writing {
                    compression,
                    v2,
                    dictionary,
                    delta,
                    split: true,
                    rows_per_page: 3000,
                    rows_per_group: 20_000,
                    ..Writing::default()
                };
                let options = ParquetOptions {
                    weight: table.weight.as_ref().map(|_| "w".to_owned()),
                    time: table.time.as_ref().map(|_| "t".to_owned()),
                    on_invalid: OnInvalid::Skip,
                    ..ParquetOptions::default()
                };
                files.push((
                    format!("{compression:?} v2 {v2} dictionary {dictionary} delta {delta}"),
                    table.write(&writing),
                    options,
                ));
            }
        }
        // Pages of 40,000 strings in `DELTA_BYTE_ARRAY`, which take more bytes than their pages.
        files.push((
            "delta, pages of 40,000 strings".to_owned(),
            strings.write(&Writing {
                delta: true,
                dictionary: false,
                rows_per_page: 40_000,
                rows_per_group: 50_000,
                ..Writing::default()
            }),
            ParquetOptions {
                weight: Some("w".to_owned()),
                time: Some("t".to_owned()),
                on_invalid: OnInvalid::Skip,
                ..ParquetOptions::default()
            },
        ));
        // 700,000 ids from 4,000 keys, a dictionary page of 48 KB and indices of 12 bits in
        // a page of 1.05 MB; then distinct ids, past the dictionary's 64 KiB, in plain pages
        // of 1.5 MB.
        let fallback = |i: u64| {
            Some(if i < 700_000 {
                format!("k{:07}", splitmix(i) % 4000).into_bytes()
            } else {
                format!("u{i:011}").into_bytes()
            })
        };
        let fallback = Table {
            ids: Ids::Strings(
                (0..920_000).map(fallback).collect(),
                (0..920_000).map(|i| fallback(i ^ 1)).collect(),
            ),
            weight: None,
            time: None,
            types: None,
            optional: false,
        };
        files.push((
            "dictionary, then plain pages of 1.5 MB".to_owned(),
            fallback.write(&Writing {
                dictionary: true,
                dictionary_bytes: 64 << 10,
                page_bytes: 1_500_000,
                ..Writing::default()
            }),
            ParquetOptions::default(),
        ));
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/parquet");
        for name in [
            "duckdb-zstd.parquet",
            "polars-zstd.parquet",
            "pyarrow-zstd-v2.parquet",
            "duckdb-strings-v2.parquet",
        ] {
            let options = ParquetOptions {
                source: Some("src".to_owned()),
                target: Some("dst".to_owned()),
                weight: Some("w".to_owned()),
                time: Some("t".to_owned()),
                on_invalid: OnInvalid::Skip,
                ..ParquetOptions::default()
            };
            files.push((
                name.to_owned(),
                std::fs::read(dir.join(name)).unwrap(),
                options,
            ));
        }
        for (name, bytes, options) in files {
            let ledger = std::sync::Arc::new(ledger::Ledger::new(None, Pages::HEAP, None));
            let memory = Memory::from(ledger.clone());
            let source = MemorySource::new(bytes);
            counting::start();
            let reader = ParquetTable::open(vec![source], &options, &memory).unwrap();
            let rows = read_blocks(&reader, &memory, |_, _| {}).unwrap().rows;
            let phases = counting::untracked_by_phase();
            #[expect(clippy::print_stderr, reason = "the peaks are the test's report")]
            {
                eprintln!(
                    "{name}: {rows} rows, ledger peak {} B, beyond it {phases:?}",
                    ledger.budget().peak()
                );
            }
            assert!(rows > 0);
            assert!(
                phases.iter().all(|p| p.1 <= UNRESERVED),
                "{name}: beyond the ledger {phases:?}"
            );
            drop(reader);
            assert_eq!(ledger.budget().used(), 0, "{name}");
        }
    });
}

/// The opening of a table holds no heap beyond its ledger, on one thread and on more: of a file whose
/// names take megabytes, of four of them, and of row groups of many blocks, whose lists grow, with
/// long names too; of thousands of files, with a table of nodes and without; and of a schema with
/// thousands of groups, one inside the other. What the table says that it keeps is what its ledger
/// counts then, and what it says of its opening, of one file on one thread, is the most that this
/// had. It fails when the names are in no budget, in none of the two or in one of them alone, when a
/// list that grows gives back more than it had, and when a list with an element for each file has no
/// room for one more, or one of the open groups of a schema is in no budget.
#[test]
fn the_opening_of_a_table_holds_no_heap_beyond_its_ledger() {
    let _alone = alone();
    use std::num::NonZeroUsize;

    use everygraph_core::{Memory, MemorySource, Pages};
    use everygraph_ingest::hooks::{ParquetTuning, open_parquet_tuned};
    use everygraph_ingest::parquet::ParquetOptions;
    use everygraph_ingest::table::EdgeTable as _;
    use support::parquet::{Crafted, Ids, Table, Values, Writing, columns, wide};

    if cfg!(miri) {
        return;
    }
    let ids = |of: i64| (0..100_000).map(|row| Some(row * of)).collect();
    let table = Table {
        ids: Ids::Int64(ids(1), ids(7)),
        weight: None,
        time: None,
        types: None,
        optional: false,
    };
    let blocks = table.write(&Writing {
        rows_per_page: 30,
        ..Writing::default()
    });
    // Two columns, whose blocks take more than the footer.
    let [source, target] = ["s", "t"].map(|name| name.repeat(800));
    let of_two = columns(
        &format!("message m {{ required int32 {source}; required int32 {target}; }}"),
        &[1, 2].map(|id| Values::Int32(vec![id; 1_000_000])),
    );
    let names = wide(4_000, &"c".repeat(1_000));
    let one = Crafted::of(&[1]);
    let deep = Crafted {
        columns: 3,
        levels: 10_000,
        ..one.clone()
    };
    let small = one.bytes();
    for (name, files, node_files, block) in [
        ("long names", vec![names.clone()], 0, 4 << 20),
        ("a folder of long names", vec![names; 4], 0, 4 << 20),
        ("many blocks", vec![blocks], 0, 2_160),
        ("long names and blocks", vec![of_two], 0, 2_160),
        ("many files", vec![small.clone(); 4_000], 0, 4 << 20),
        ("many files and nodes", vec![small; 4_000], 5, 4 << 20),
        ("many groups", vec![deep.bytes()], 0, 4 << 20),
    ] {
        let files: Vec<_> = files.into_iter().map(MemorySource::new).collect();
        let alone = files.len() == 1;
        // A file that is opened has small lists, of the columns read, until it is added: at most 256
        // files are open at once.
        let unreserved = crate::build::UNRESERVED + 256 * files.len().min(256) as u64;
        let tuning = ParquetTuning {
            step: 1 << 15,
            block,
        };
        for threads in [1, 4] {
            counting::scope(NonZeroUsize::new(threads).unwrap(), || {
                let ledger = std::sync::Arc::new(ledger::Ledger::new(None, Pages::HEAP, None));
                let memory = Memory::from(ledger.clone());
                let files = files.clone();
                counting::start();
                let options = ParquetOptions {
                    node_files,
                    node_id: (node_files > 0).then(|| "a".to_owned()),
                    ..ParquetOptions::default()
                };
                let table = open_parquet_tuned(files, &options, tuning, &memory).unwrap();
                let beyond = counting::untracked_by_phase();
                assert!(
                    beyond.iter().all(|p| p.1 <= unreserved),
                    "{name}, {threads} threads: {beyond:?}"
                );
                let (kept, (_, opening)) = (table.holds().header, table.opening());
                let budget = ledger.budget();
                assert_eq!(budget.used(), kept, "{name}, {threads} threads");
                if threads == 1 && alone {
                    // It counts the list of the files that are opened, which the first is not in.
                    let more = (kept + opening).checked_sub(budget.peak());
                    assert!(more.is_some_and(|more| more < 4 << 10), "{name}: {more:?}");
                }
                drop(table);
                assert_eq!(budget.used(), 0, "{name}");
            });
        }
    }
}

/// A build from a Parquet file holds no heap beyond its ledger, on one thread and on more: the
/// blocks in flight with what is found of the values of their dictionaries, the tallies with the
/// problems of their invalid rows, and what the build makes of the rows; of a file of many row
/// groups, what the table keeps of each, and of one of long names, these. It fails when a buffer of
/// rows, what is found of a dictionary, or the lists of the table are in no budget, these also while
/// the build takes them.
#[test]
fn a_build_from_parquet_holds_no_heap_beyond_its_ledger() {
    let _alone = alone();
    use std::num::NonZeroUsize;

    use everygraph_core::{Memory, MemorySource, Pages};
    use everygraph_format::container::Provenance;
    use everygraph_ingest::build::{BuildOptions, GraphOptions, Silent, build};
    use everygraph_ingest::parquet::{ParquetOptions, ParquetTable};
    use everygraph_ingest::text::OnInvalid;
    use support::parquet::{Ids, Table, TimeType, Writing, wide};

    if cfg!(miri) {
        return;
    }
    let scratch = support::dictionary::Files::new(
        std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("heap-{}-from-parquet", std::process::id())),
    );
    let n = 200_000_u64;
    let node = |i: u64| splitmix(i) % 20_000;
    let key = |i: u64| Some(format!("{:0200}", node(i)).into_bytes());
    let strings = Ids::Strings(
        (0..n).map(|i| key(2 * i).filter(|_| i % 7 != 0)).collect(),
        (0..n).map(|i| key(2 * i + 1)).collect(),
    );
    let integers = |nodes: u64| {
        let id = |i: u64| Some((splitmix(i) % nodes).cast_signed());
        Ids::Int64(
            (0..n).map(|i| id(2 * i)).collect(),
            (0..n).map(|i| id(2 * i + 1)).collect(),
        )
    };
    let mut files = vec![("long names", wide(4_000, &"c".repeat(1_000)), 1, false)];
    // Of a dictionary as large as a page can be, what is found of it is the most of a block.
    for (name, ids, values, rows_per_group) in [
        ("integers", integers(20_000), false, 30_000),
        ("a large dictionary", integers(120_000), false, 200_000),
        ("strings", strings, true, 30_000),
        ("many row groups", integers(20_000), false, 10),
    ] {
        let time = (0..n).map(|i| Some(i.cast_signed())).collect();
        let table = Table {
            ids,
            weight: values.then(|| (0..n).map(|i| Some((i % 9) as f64)).collect()),
            time: values.then_some((TimeType::Micros, time)),
            types: None,
            optional: values,
        };
        let file = table.write(&Writing {
            dictionary: true,
            rows_per_page: 3_000,
            rows_per_group,
            ..Writing::default()
        });
        files.push((name, file, n, values));
    }
    let mut failures = Vec::new();
    for (name, file, rows, values) in files {
        for threads in [4, 1] {
            let threads = NonZeroUsize::new(threads).unwrap();
            counting::scope(threads, || {
                let ledger = std::sync::Arc::new(ledger::Ledger::new(None, Pages::HEAP, None));
                let memory = Memory::from(ledger.clone());
                let options = ParquetOptions {
                    weight: values.then(|| "w".to_owned()),
                    time: values.then(|| "t".to_owned()),
                    on_invalid: OnInvalid::Skip,
                    ..ParquetOptions::default()
                };
                let source = MemorySource::new(file.clone());
                let sink = MemorySource::new(Vec::with_capacity(32 << 20));
                counting::start();
                let reader = ParquetTable::open(vec![source], &options, &memory).unwrap();
                let options = BuildOptions::new(GraphOptions::default(), threads);
                let built = build(&reader, &options, &memory, &scratch, sink, &Silent);
                let (_sink, report) = built.unwrap().commit(Provenance::default()).unwrap();
                let phases = counting::untracked_by_phase();
                assert_eq!(report.rows, rows);
                assert_eq!(report.rejected > 0, values);
                #[expect(clippy::print_stderr, reason = "the peaks are the test's report")]
                {
                    eprintln!(
                        "{name}, {threads} threads: ledger peak {} B, beyond it {phases:?}",
                        ledger.budget().peak()
                    );
                }
                let most = crate::build::UNRESERVED;
                let beyond = phases.iter().filter(|p| p.1 > most);
                failures.extend(beyond.map(|p| format!("{name}, {threads} threads: {p:?}")));
            });
        }
    }
    assert!(failures.is_empty(), "beyond the ledger: {failures:#?}");
}

/// A build holds the problems of its invalid rows within its ledger, however many it is asked to
/// keep: those of many small row groups, more than one group has, and those of one large group,
/// which only the first read of a block keeps. A text likewise.
#[test]
fn the_problems_of_a_build_stay_within_its_ledger() {
    let _alone = alone();
    use std::num::NonZeroUsize;

    use everygraph_core::{Memory, MemorySource, Pages};
    use everygraph_ingest::build::{BuildOptions, GraphOptions, Silent, build};
    use everygraph_ingest::parquet::{ParquetOptions, ParquetTable};
    use everygraph_ingest::text::{IdType, OnInvalid, TextOptions};
    use support::parquet::{Ids, Table, Writing};

    if cfg!(miri) {
        return;
    }
    let scratch = support::dictionary::Files::new(
        std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("heap-{}-problems", std::process::id())),
    );
    let n = 200_000_i64;
    let table = Table {
        ids: Ids::Int64(
            (0..n).map(|i| (i % 10 == 0).then_some(i % 5_000)).collect(),
            (0..n).map(|i| Some(i % 4_999)).collect(),
        ),
        weight: None,
        time: None,
        types: None,
        optional: true,
    };
    let text: String = (0..n)
        .map(|i| {
            if i % 10 == 0 {
                format!("{} {}\n", i % 5_000, i % 4_999)
            } else {
                "x 1\n".into()
            }
        })
        .collect();
    let threads = NonZeroUsize::new(4).unwrap();
    let mut failures = Vec::new();
    let mut check = |name: &str, build: &(dyn Fn(&Memory, MemorySource<Vec<u8>>) + Sync)| {
        counting::scope(threads, || {
            let ledger = std::sync::Arc::new(ledger::Ledger::new(None, Pages::HEAP, None));
            let memory = Memory::from(ledger);
            let sink = MemorySource::new(Vec::with_capacity(8 << 20));
            build(&memory, sink);
            let phases = counting::untracked_by_phase();
            let beyond = (phases.iter()).filter(|p| p.1 > crate::build::UNRESERVED);
            failures.extend(beyond.map(|p| format!("{name}: {p:?}")));
        });
    };
    let options = BuildOptions::new(GraphOptions::default(), threads);
    for group in [100, 200_000] {
        let file = table.write(&Writing {
            rows_per_group: group,
            ..Writing::default()
        });
        check(&format!("row groups of {group}"), &|memory, sink| {
            let asked = ParquetOptions {
                on_invalid: OnInvalid::Skip,
                max_problems: 1_000_000,
                ..ParquetOptions::default()
            };
            let source = MemorySource::new(file.clone());
            counting::start();
            let reader = ParquetTable::open(vec![source], &asked, memory).unwrap();
            build(&reader, &options, memory, &scratch, sink, &Silent).unwrap();
        });
    }
    for chunk in [1 << 12, 4 << 20] {
        check(&format!("a text in blocks of {chunk}"), &|memory, sink| {
            let asked = TextOptions {
                ids: IdType::Integer,
                on_invalid: OnInvalid::Skip,
                max_problems: 1_000_000,
                ..TextOptions::default()
            };
            let source = MemorySource::new(text.as_bytes());
            // It is opened in no budget: what it holds from there is the build's.
            let reader = everygraph_ingest::hooks::open_with_chunk(source, &asked, chunk).unwrap();
            counting::start();
            build(&reader, &options, memory, &scratch, sink, &Silent).unwrap();
        });
    }
    assert!(failures.is_empty(), "beyond the ledger: {failures:#?}");
}

/// What `ruzstd` 0.9.1 holds for a zstd Parquet page stays within the reservation of
/// its decompressor: for a valid page whose blocks declare 43,689 then 43,690
/// sequences, where its list of sequences doubles (the old list beside the new one,
/// 1.57 MB, from a frame of 48 bytes); for damaged pages that decode to 64 MiB
/// while their header declares 32 KiB, in a window of 128 MiB or in one segment; and
/// for blocks whose Huffman literals run past their count or whose table runs zeros to
/// its end, alone in a page or after the valid page's blocks; and for a dictionary page
/// of 4.26 MiB before a data page of 5 bytes, whose decoder needs the window of the
/// dictionary page.
#[test]
fn a_zstd_page_holds_no_more_than_its_decompressor_reserves() {
    let _alone = alone();
    use everygraph_core::{Memory, MemorySource, Pages};
    use everygraph_ingest::parquet::{ParquetError, ParquetOptions, ParquetTable};
    use support::parquet::{Crafted, read_blocks};

    if cfg!(miri) {
        return;
    }
    scope(|| {
        // 15 bytes, then 87,379 matches of 3: 262,152 bytes, 32,769 values of 8 bytes, in
        // a window of 128 MiB.
        let (first, second) = (matches(43_689), matches(43_690));
        let lead = [
            (0, 15, &b"abcdefghijklmno"[..]),
            (2, first.len(), &first[..]),
            (2, second.len(), &second[..]),
        ];
        let valid = zstd_frame(&[0x00, 0x88], &lead);
        let (overrun, zeros) = (huffman_overrun(), zero_runs());
        let alone = |block: &[u8]| zstd_frame(&[0x00, 0x88], &[(2, block.len(), block)]);
        let after = |block: &[u8]| {
            let mut blocks = lead.to_vec();
            blocks.push((2, block.len(), block));
            zstd_frame(&[0x00, 0x88], &blocks)
        };
        let page = |frame: Vec<u8>, values: i32| Crafted {
            codec: 6,
            declared_uncompressed: values * 8,
            declared_compressed: i32::try_from(frame.len()).unwrap(),
            page: frame,
            values,
            rows: i64::from(values),
            ..Crafted::of(&[])
        };
        // 64 MiB of RLE blocks, in a window of 128 MiB, or in one segment that declares
        // them.
        let rle = vec![(1, 32 << 10, &b"x"[..]); 2048];
        let damaged = zstd_frame(&[0x00, 0x88], &rle);
        let segment = zstd_frame(&[0xa0, 0, 0, 0, 4], &rle);
        // Raw blocks, then an RLE block of as many bytes as the frame adds to them: a
        // page of 558,080 values of 8 bytes that states one size, as the file writes it,
        // 8 KiB more than its decoder's ring holds before it doubles.
        let values = vec![b'x'; 4_464_640 - 115];
        let mut blocks: Vec<_> = values.chunks(128 << 10).map(|b| (0, b.len(), b)).collect();
        blocks.push((1, 115, b"x"));
        let dictionary = zstd_frame(&[0x00, 0x88], &blocks);
        assert_eq!(dictionary.len(), 4_464_640);
        // One index of 20 bits, 0, in a run (`RLE_DICTIONARY`).
        let index = [20, 2, 0, 0, 0];
        let indices = zstd_frame(&[0x00, 0x00], &[(0, 5, &index)]);
        let dictionary = Crafted {
            declared_uncompressed: 5,
            declared_compressed: i32::try_from(indices.len()).unwrap(),
            page: indices,
            values: 1,
            rows: 1,
            dictionary: Some((dictionary, 558_080)),
            codec: 6,
            ..Crafted::of(&[])
        };
        let options = ParquetOptions::default();
        for (name, file, rows) in [
            ("a dictionary page", dictionary, Some(1)),
            ("valid", page(valid, 32_769), Some(32_769)),
            ("damaged", page(damaged, 4096), None),
            ("one segment", page(segment, 4096), None),
            ("Huffman literals", page(alone(&overrun), 4096), None),
            (
                "Huffman literals after",
                page(after(&overrun), 32_769),
                None,
            ),
            ("runs of zeros", page(alone(&zeros), 4096), None),
            ("runs of zeros after", page(after(&zeros), 32_769), None),
        ] {
            let ledger = std::sync::Arc::new(ledger::Ledger::new(None, Pages::HEAP, None));
            let memory = Memory::from(ledger.clone());
            let source = MemorySource::new(file.bytes());
            counting::start();
            let reader = ParquetTable::open(vec![source], &options, &memory).unwrap();
            let read = read_blocks(&reader, &memory, |_, _| {}).map(|summary| summary.rows);
            let phases = counting::untracked_by_phase();
            match rows {
                Some(rows) => assert_eq!(read.unwrap(), rows, "{name}"),
                None => assert!(
                    matches!(read, Err(ParquetError::InvalidInput(_))),
                    "{read:?}"
                ),
            }
            assert!(
                phases.iter().all(|p| p.1 <= 8 << 10),
                "{name}: beyond the ledger {phases:?}"
            );
        }
    });
}
