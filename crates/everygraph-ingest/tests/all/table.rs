// SPDX-License-Identifier: Apache-2.0 OR MIT

//! One door for every input: the same rows as text, as the columns of a Parquet file and
//! as arrays in memory give the same graph file.

use std::num::NonZeroUsize;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use everygraph_core::{Budget, Memory, MemorySource, widen};
use everygraph_format::container::{Container, Provenance};
use everygraph_ingest::build::{
    BuildError, BuildOptions, BuildPhase, GraphOptions, PROVENANCE, Progress, Report, Silent,
};
use everygraph_ingest::hooks::{self, BUILD_TUNING, BuildTuning, build_tuned, open_with_chunk};
use everygraph_ingest::ids::{KeyKind, MemoryScratch};
use everygraph_ingest::parquet::{ParquetError, ParquetOptions, ParquetReader};
use everygraph_ingest::table::{EdgeTable, Edges, Say, Tally as _};
use everygraph_ingest::text::{OnInvalid, TextError};
use proptest::prelude::*;

use crate::parquet::{Key, csv, expected, options_for, table, text_options, writing};
use crate::support::Changing;
use crate::support::arrays::{Arrays, Ids};
use crate::support::build::{SMALL, SPILLING, all_options, section_of};
use crate::support::parquet::{Ids as TableIds, Table, Values, Writing, columns};

/// The graph file of `table`, and its report.
fn built(
    table: &impl EdgeTable,
    options: &BuildOptions,
    (tuning, budget): (&BuildTuning, u64),
    progress: &dyn Progress,
) -> Result<(Vec<u8>, Report), BuildError> {
    let memory = Memory::from(Arc::new(Budget::new(budget)));
    let sink = MemorySource::new(Vec::new());
    let unfinished = build_tuned(
        table,
        options,
        &memory,
        &MemoryScratch,
        sink,
        progress,
        tuning,
    )?;
    let (sink, report) = unfinished.commit(Provenance::default())?;
    Ok((sink.into_inner(), report))
}

/// The sections of `file` but its provenance, each with its place.
fn sections(file: &[u8]) -> Vec<(String, u64, Vec<u8>)> {
    let entries = Container::open(MemorySource::new(file)).unwrap();
    let sections = entries
        .entries()
        .iter()
        .filter(|entry| *entry.name != *PROVENANCE);
    let read = |name: &str| section_of(file, name).unwrap();
    sections
        .map(|entry| (entry.name.to_string(), entry.offset, read(&entry.name)))
        .collect()
}

/// The valid rows of `table` as arrays, read as `parquet` reads its columns.
fn arrays(table: &Table, parquet: &impl EdgeTable, (block, batch): (usize, usize)) -> Arrays {
    let (rows, _) = expected(table);
    let ids = |end: fn(&crate::parquet::Row) -> &Key| {
        let mut ids = match table.ids {
            TableIds::Int64(..) => Ids::Int(Vec::new()),
            TableIds::UInt32(..) => Ids::UInt(Vec::new()),
            TableIds::Strings(..) => Ids::Bytes(Vec::new(), Vec::new()),
        };
        for row in &rows {
            match (&mut ids, end(row)) {
                (Ids::Int(ids), Key::Signed(id)) => ids.push(*id),
                (Ids::UInt(ids), Key::Int(id)) => ids.push(*id),
                (Ids::Bytes(bytes, ends), Key::Bytes(id)) => {
                    bytes.extend(id);
                    ends.push(bytes.len());
                }
                _ => unreachable!("a column has one type"),
            }
        }
        ids
    };
    let weight = |_| rows.iter().map(|row| f64::from_bits(row.weight.unwrap()));
    Arrays {
        columns: parquet.columns(),
        source: ids(|row| &row.source),
        target: ids(|row| &row.target),
        weight: table.weight.as_ref().map(|w| weight(w).collect()),
        time: (table.time.as_ref()).map(|_| rows.iter().map(|row| row.time.unwrap()).collect()),
        block,
        batch,
    }
}

proptest! {
    #![proptest_config(everygraph_oracle::strategies::config(128))]

    /// The same rows give the same graph file but for its provenance, whatever holds them,
    /// however they are cut into blocks and batches, in memory and with spills, on one thread
    /// and on more. It fails when a table gives its rows in another order, or a batch the row
    /// of another.
    #[test]
    fn the_same_rows_give_the_same_file(
        table in table(),
        writing in writing(),
        (step, block, batch, chunk) in (1..70_usize, 1..90_usize, 1..40_usize, 1..300_usize),
        (directed, graph, threads, spills) in
            (any::<bool>(), 0..6_usize, 1..5_usize, any::<bool>()),
    ) {
        let graph = all_options(directed)[graph];
        let options = BuildOptions::new(graph, NonZeroUsize::new(threads).unwrap());
        let how = (if spills { &SPILLING } else { &SMALL }, 1 << 30);
        let memory = Memory::unlimited();
        let file = MemorySource::new(table.write(&writing));
        let parquet = ParquetReader::open(file, &options_for(&table), &memory).unwrap();
        let parquet = hooks::parquet_with_step(parquet, step);
        let (of_parquet, report) = built(&parquet, &options, how, &Silent).unwrap();

        let arrays = arrays(&table, &parquet, (block, batch));
        let (of_arrays, _) = built(&arrays, &options, how, &Silent).unwrap();
        prop_assert_eq!(sections(&of_parquet), sections(&of_arrays));

        let source = MemorySource::new(csv(&table));
        let (of_text, text_report) = match open_with_chunk(source, &text_options(&table), chunk) {
            // Too few of the first rows are valid.
            Err(TextError::NotATable { .. }) => return Ok(()),
            opened => built(&opened.unwrap(), &options, how, &Silent).unwrap(),
        };
        prop_assert_eq!(sections(&of_parquet), sections(&of_text));
        prop_assert_eq!(report.counts(), text_report.counts());
    }
}

/// A table of `rows` rows, with sources from `source` on, and targets from `target` on, among
/// `rows` identifiers in a ring.
fn ring(rows: i64, source: i64, target: i64, written: &Writing) -> Vec<u8> {
    let ids = |first: i64| (0..rows).map(|row| Some((first + row) % rows)).collect();
    let table = Table {
        ids: TableIds::Int64(ids(source), ids(target)),
        weight: None,
        time: None,
        kind: None,
        optional: false,
    };
    table.write(written)
}

/// Sets a flag when `phase` begins.
struct FlagAt(BuildPhase, Arc<AtomicBool>);

impl Progress for FlagAt {
    fn begin(&self, phase: BuildPhase, _: Option<u64>) {
        if phase == self.0 {
            self.1.store(true, Ordering::Relaxed);
        }
    }
}

/// A Parquet file rewritten or cut between the two reads of a build is refused, as a text is:
/// also when one column alone has changed, and every identifier is still one of the first read.
#[test]
fn a_parquet_file_that_changes_while_it_is_read_is_refused() {
    let written = Writing {
        rows_per_group: 100,
        ..Writing::default()
    };
    let before = ring(1_000, 0, 1, &written);
    let cut = before[..before.len() / 2].to_vec();
    let other = [(5, 6), (5, 1), (0, 6)].map(|(s, t)| ring(1_000, s, t, &written));
    assert!(other.iter().all(|other| other.len() == before.len()));
    for after in other.into_iter().chain([cut]) {
        let source = Changing::new(before.clone(), after);
        let flag = FlagAt(BuildPhase::Identifiers, Arc::clone(&source.switched));
        let memory = Memory::unlimited();
        let reader = ParquetReader::open(source, &ParquetOptions::default(), &memory).unwrap();
        let options = BuildOptions::new(GraphOptions::default(), NonZeroUsize::MIN);
        let result = built(&reader, &options, (&BUILD_TUNING, 1 << 30), &flag);
        assert!(
            matches!(result, Err(BuildError::InputChanged)),
            "{result:?}"
        );
    }
}

/// A page with more rows than when the file was opened is a file that changed.
#[test]
fn a_page_header_that_changes_is_a_change_of_the_file() {
    let written = |rows_per_page| {
        let how = Writing {
            rows_per_page,
            ..Writing::default()
        };
        ring(100, 0, 1, &how)
    };
    let source = Changing::new(written(10), written(100));
    let flag = FlagAt(BuildPhase::Reading, Arc::clone(&source.switched));
    let memory = Memory::unlimited();
    let reader = ParquetReader::open(source, &ParquetOptions::default(), &memory).unwrap();
    let options = BuildOptions::new(GraphOptions::default(), NonZeroUsize::MIN);
    let result = built(&reader, &options, (&BUILD_TUNING, 1 << 30), &flag);
    assert!(
        matches!(result, Err(BuildError::InputChanged)),
        "{result:?}"
    );
}

/// What a Parquet table says of its blocks holds for each of them, in pages of a few rows and
/// in one page a row group: the memory of its largest row group, the batches that its pages
/// end, and the problems of a group of invalid rows. Every row has two identifiers of its own.
#[test]
fn a_parquet_table_says_the_most_that_a_block_holds() {
    let ids = |end: i64| {
        let id = move |row| (end > 0 || row % 3 != 0).then_some(2 * row + end);
        (0..2_300_i64).map(id).collect()
    };
    let table = Table {
        ids: TableIds::Int64(ids(0), ids(1)),
        weight: None,
        time: None,
        kind: None,
        optional: true,
    };
    let options = ParquetOptions {
        max_problems: 600,
        ..options_for(&table)
    };
    let memory = Memory::unlimited();
    for (page, short) in [(7, true), (1_000, false)] {
        let source = MemorySource::new(table.write(&Writing {
            rows_per_page: page,
            rows_per_group: 1_000,
            ..Writing::default()
        }));
        let reader = ParquetReader::open(source, &options, &memory).unwrap();
        let reader = hooks::parquet_with_step(reader, 5);
        let sizes = reader.block_sizes();
        assert_eq!(reader.ids_at_most(), 4_600);
        let groups = 0..reader.blocks().unwrap();
        let of_groups: Vec<u64> = groups.clone().map(|g| reader.row_group_memory(g)).collect();
        assert_eq!(Some(&sizes.memory), of_groups.iter().max());
        assert!(short || of_groups[2] < of_groups[0], "{of_groups:?}");
        for block in groups {
            let mut batches = 0;
            let each = |_: Edges<'_>| {
                batches += 1;
                Ok::<_, BuildError>(())
            };
            let mut buffers = reader.buffers(&memory);
            let mut tally = reader
                .read_block(block, &mut buffers, Say::All(None), each)
                .unwrap();
            let problems = tally.problems();
            assert!(problems.len() >= 100, "{} problems", problems.len());
            let names: usize = problems.iter().map(|p| p.column.capacity()).sum();
            let held = widen(problems.capacity() * size_of_val(&problems[0]) + names);
            assert!(held <= sizes.problems, "{held} bytes of problems");
            let full = tally.rows().div_ceil(sizes.batch_rows);
            assert!(!short || batches > full, "{batches} batches, {full} full");
            assert!(batches <= full + sizes.batches, "{batches} batches");
        }
    }
}

/// Nothing is remarked of a row whose identifier does not fit the kind, in columns without a
/// null too, which are copied whole.
#[test]
fn nothing_is_remarked_of_a_row_left_out_of_whole_columns() {
    let id = |row: usize| match row % 300 {
        7 => b"zz".to_vec(),
        _ => row.to_string().into_bytes(),
    };
    let schema = "message t {
        required binary src (STRING); required binary dst (STRING); required int64 w;
    }";
    // No float holds this weight.
    let weight = (1 << 53) + 1;
    let bytes = columns(
        schema,
        &[
            Values::Bytes((0..1_000).map(id).collect()),
            Values::Bytes((1..1_001).map(id).collect()),
            Values::Int64(vec![weight; 1_000]),
        ],
    );
    let asked = ParquetOptions {
        weight: Some("w".to_owned()),
        on_invalid: OnInvalid::Skip,
        ..ParquetOptions::default()
    };
    let source = MemorySource::new(bytes);
    let reader = ParquetReader::open(source, &asked, &Memory::unlimited()).unwrap();
    let mut options = BuildOptions::new(GraphOptions::default(), NonZeroUsize::MIN);
    options.ids = options.ids.with_kind(KeyKind::Integers);
    let (_, report) = built(&reader, &options, (&BUILD_TUNING, 1 << 30), &Silent).unwrap();
    // Four are sources, and four targets.
    assert_eq!((report.rejected, report.remarks.rounded_weights), (8, 992));
}

/// A build refuses a Parquet file with an invalid row, and says how many it has; it leaves
/// them out when it is asked to. An identifier that does not fit the kind asked for makes its
/// row invalid too, and nothing is remarked of its weight.
#[test]
fn invalid_rows_of_a_parquet_file_are_refused_or_left_out() {
    let id = |id: &str| Some(id.as_bytes().to_vec());
    let table = Table {
        ids: TableIds::Strings(
            vec![id("1"), id("2"), None, id("x"), id("4")],
            vec![id("2"), id("3"), id("1"), id("1"), id("1")],
        ),
        weight: Some([1.0, 2.0, 3.0, 4.0, 5.0].map(Some).to_vec()),
        time: None,
        kind: None,
        optional: true,
    };
    let bytes = table.write(&Writing::default());
    let mut options = BuildOptions::new(GraphOptions::default(), NonZeroUsize::MIN);
    let build = |on_invalid, options: &BuildOptions| {
        let asked = ParquetOptions {
            on_invalid,
            ..options_for(&table)
        };
        let source = MemorySource::new(bytes.clone());
        let reader = ParquetReader::open(source, &asked, &Memory::unlimited()).unwrap();
        built(&reader, options, (&BUILD_TUNING, 1 << 30), &Silent).map(|(_, report)| report)
    };
    match build(OnInvalid::Refuse, &options) {
        Err(BuildError::Parquet(ParquetError::InvalidRows(summary))) => {
            assert_eq!((summary.rows, summary.invalid_rows), (4, 1));
        }
        other => panic!("{other:?}"),
    }
    let report = build(OnInvalid::Skip, &options).unwrap();
    assert_eq!((report.rows, report.rejected, report.nodes), (5, 1, 5));
    options.ids = options.ids.with_kind(KeyKind::Integers);
    let report = build(OnInvalid::Skip, &options).unwrap();
    assert_eq!((report.rows, report.rejected, report.nodes), (5, 2, 4));
}
