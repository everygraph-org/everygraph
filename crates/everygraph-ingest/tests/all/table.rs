// SPDX-License-Identifier: Apache-2.0 OR MIT

//! One door for every input: the same rows as text, as the columns of a Parquet file and
//! as arrays in memory give the same graph file.

use std::num::NonZeroUsize;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use everygraph_core::{Budget, Memory, MemorySource, widen};
use everygraph_format::container::{Container, Provenance};
use everygraph_ingest::build::{
    BuildError, BuildOptions, BuildPhase, GraphOptions, PROVENANCE, Progress, Report, Silent,
};
use everygraph_ingest::hooks::{
    BUILD_TUNING, BuildTuning, ParquetTuning, build_tuned, open_parquet_tuned, open_with_chunk,
};
use everygraph_ingest::ids::{KeyKind, MemoryScratch};
use everygraph_ingest::parquet::{ParquetError, ParquetOptions, ParquetTable};
use everygraph_ingest::table::{EdgeTable, Edges, Say, Tally as _};
use everygraph_ingest::text::{OnInvalid, TextError};
use proptest::prelude::*;

use crate::parquet::{
    Key, Row, csv, expected, options_for, rows_of_blocks, table, text_options, writing,
};
use crate::support::Changing;
use crate::support::arrays::{Arrays, Ids};
use crate::support::build::{SMALL, SPILLING, all_options, section_of};
use crate::support::parquet::{
    Crafted, Ids as TableIds, Table, TimeType, Values, Writing, columns, repeated,
};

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

/// The valid rows of `table` as arrays, read as `parquet` reads its columns; those of its first
/// `nodes` rows whose source is one are a table of nodes, of their sources.
fn arrays(
    table: &Table,
    nodes: usize,
    parquet: &impl EdgeTable,
    (block, batch): (usize, usize),
) -> Arrays {
    let of_nodes = |mut table: Table| {
        match &mut table.ids {
            TableIds::Int64(s, d) => d.clone_from(s),
            TableIds::UInt32(s, d) => d.clone_from(s),
            TableIds::Strings(s, d) => d.clone_from(s),
            TableIds::Uuids(s, d) => d.clone_from(s),
        }
        (table.weight, table.time, table.types) = (None, None, None);
        expected(&table).0
    };
    let node_rows = (nodes > 0).then(|| of_nodes(table.of(0..nodes)));
    let table = &table.of(nodes..table.rows());
    let (rows, _) = expected(table);
    let ids = |rows: &[Row], end: fn(&Row) -> &Key| {
        let mut ids = match table.ids {
            TableIds::Int64(..) => Ids::Int(Vec::new()),
            TableIds::UInt32(..) => Ids::UInt(Vec::new()),
            TableIds::Strings(..) | TableIds::Uuids(..) => Ids::Bytes(Vec::new(), Vec::new()),
        };
        for row in rows {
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
    let names = |end: usize| {
        let (mut bytes, mut ends) = (Vec::new(), Vec::new());
        for row in &rows {
            bytes.extend(&row.types.as_ref().unwrap()[end]);
            ends.push(bytes.len());
        }
        Ids::Bytes(bytes, ends)
    };
    let weight = |_| rows.iter().map(|row| f64::from_bits(row.weight.unwrap()));
    Arrays {
        columns: parquet.columns(),
        nodes: node_rows.map(|rows| ids(&rows, |row| &row.source)),
        source: ids(&rows, |row| &row.source),
        target: ids(&rows, |row| &row.target),
        weight: table.weight.as_ref().map(|w| weight(w).collect()),
        time: (table.time.as_ref()).map(|_| rows.iter().map(|row| row.time.unwrap()).collect()),
        types: table.types.as_ref().map(|_| [0, 1].map(names)),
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
        (step, pages, block, batch, chunk) in
            (1..70_usize, 0..2_000_u64, 1..90_usize, 1..40_usize, 1..300_usize),
        (directed, graph, threads, spills) in
            (any::<bool>(), 0..6_usize, 1..5_usize, any::<bool>()),
    ) {
        let graph = all_options(directed)[graph];
        let options = BuildOptions::new(graph, NonZeroUsize::new(threads).unwrap());
        let how = (if spills { &SPILLING } else { &SMALL }, 1 << 30);
        let files = vec![MemorySource::new(table.write(&writing))];
        let tuning = ParquetTuning { step, block: pages };
        let parquet = open_parquet_tuned(files, &options_for(&table), tuning, &Memory::unlimited()).unwrap();
        let (of_parquet, report) = match built(&parquet, &options, how, &Silent) {
            // No row is valid.
            Err(BuildError::Parquet(ParquetError::InvalidRows(rows))) if rows.rows == 0 => {
                return Ok(());
            }
            built => built.unwrap(),
        };

        let arrays = arrays(&table, 0, &parquet, (block, batch));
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

proptest! {
    #![proptest_config(everygraph_oracle::strategies::config(128))]

    /// The rows of many files, each written in its own way, and a table of nodes of some give the
    /// graph file of the same rows in arrays. It fails when a file is read in the place of
    /// another, or a row of nodes as one of edges.
    #[test]
    fn many_files_and_a_table_of_nodes_give_the_file_of_their_rows(
        table in table(),
        writing in proptest::collection::vec(writing(), 1..5),
        (nodes, node_files) in (0..60_usize, 0..3_usize),
        (step, pages, block, batch) in (1..70_usize, 0..2_000_u64, 1..90_usize, 1..40_usize),
        (graph, threads, spills) in (0..6_usize, 1..5_usize, any::<bool>()),
    ) {
        let rows = table.rows();
        let nodes = if node_files == 0 { 0 } else { nodes.min(rows) };
        // A table of nodes does not say the type of each.
        let types = table.types.filter(|_| node_files == 0);
        let table = Table { types, ..table };
        let cut = |rows: std::ops::Range<usize>, files: usize| {
            let of_file = rows.len().div_ceil(files).max(1);
            (0..files).map(move |file| {
                let at = |file: usize| (rows.start + file * of_file).min(rows.end);
                at(file)..at(file + 1)
            })
        };
        let edge_files = writing.len();
        let ways = writing.iter().cycle();
        let of_nodes = (node_files > 0).then(|| cut(0..nodes, node_files));
        let files: Vec<_> = (of_nodes.into_iter().flatten().chain(cut(nodes..rows, edge_files)))
            .zip(ways)
            .map(|(rows, writing)| MemorySource::new(table.of(rows).write(writing)))
            .collect();
        let asked = ParquetOptions {
            node_files,
            node_id: Some("SRC".to_owned()),
            ..options_for(&table)
        };
        let tuning = ParquetTuning { step, block: pages };
        let parquet = open_parquet_tuned(files, &asked, tuning, &Memory::unlimited()).unwrap();
        let graph = all_options(true)[graph];
        let options = BuildOptions::new(graph, NonZeroUsize::new(threads).unwrap());
        let how = (if spills { &SPILLING } else { &SMALL }, 1 << 30);
        let (of_parquet, report) = match built(&parquet, &options, how, &Silent) {
            // No row is valid.
            Err(BuildError::Parquet(ParquetError::InvalidRows(rows))) if rows.rows == 0 => {
                return Ok(());
            }
            built => built.unwrap(),
        };
        let arrays = arrays(&table, nodes, &parquet, (block, batch));
        let (of_arrays, valid) = built(&arrays, &options, how, &Silent).unwrap();
        prop_assert_eq!(sections(&of_parquet), sections(&of_arrays));
        // Rows are of edges, those left out are of nodes too.
        prop_assert_eq!(report.rows, widen(rows - nodes));
        let valid_nodes = arrays.nodes.as_ref().map_or(0, Ids::len);
        prop_assert_eq!(widen(rows) - report.rejected, valid.rows + widen(valid_nodes));
    }
}

/// A block of a large row group starts at a page of one column and inside a page of another,
/// before which it goes past the rows of its neighbour: in each encoding, with nulls and without.
#[test]
fn blocks_that_start_inside_a_page_give_the_rows_from_there_on() {
    let rows = 6_000_i64;
    let id = move |row: i64, end: i64| Some((row * 7_919 + end) % 97);
    let text = move |row: i64, end: i64| id(row, end).map(|id| format!("user_{id}").into_bytes());
    let all = |of: &dyn Fn(i64) -> Option<i64>| (0..rows).map(of).collect::<Vec<_>>();
    for (nulls, dictionary, delta) in (0..8).map(|n| (n & 1 > 0, n & 2 > 0, n & 4 > 0)) {
        let there = move |row: i64| !nulls || row % 11 > 0;
        let integers = TableIds::Int64(
            all(&|row| id(row, 0).filter(|_| there(row))),
            all(&|row| id(row, 1).filter(|_| there(row + 3))),
        );
        let names =
            |end: i64| (0..rows).map(move |row| text(row, end).filter(|_| there(row + end)));
        for ids in [
            integers,
            TableIds::Strings(names(0).collect(), names(1).collect()),
        ] {
            let table = Table {
                ids,
                weight: Some((0..rows).map(|row| Some((row % 89) as f64)).collect()),
                time: Some((TimeType::Date, all(&|row| Some(row / 100)))),
                types: None,
                optional: nulls,
            };
            let file = table.write(&Writing {
                dictionary,
                delta,
                page_bytes: 777,
                rows_per_page: 500,
                ..Writing::default()
            });
            let tuning = ParquetTuning {
                step: 64,
                block: 1 << 13,
            };
            let source = vec![MemorySource::new(file)];
            let memory = Memory::unlimited();
            let reader = open_parquet_tuned(source, &options_for(&table), tuning, &memory).unwrap();
            assert!(reader.blocks().unwrap() > 2, "{:?}", reader.blocks());
            let (read, summary) = rows_of_blocks(&reader).unwrap();
            let (want, invalid) = expected(&table);
            let how = (nulls, dictionary, delta);
            assert!(read == want, "{how:?}");
            assert_eq!(summary.invalid_rows, invalid, "{how:?}");
        }
    }
}

/// A block has four times what the next one may do again of it, the values that this goes past
/// among it: those that go up by a steady step take almost no bytes.
#[test]
fn a_block_has_four_times_the_rows_that_the_next_goes_past() {
    let page = 500_u32;
    let ids = |first| (0..16 * page).map(|row| Some(first + row)).collect();
    let table = Table {
        ids: TableIds::UInt32(ids(0), ids(1)),
        weight: None,
        time: None,
        types: None,
        optional: false,
    };
    for delta in [false, true] {
        let file = table.write(&Writing {
            delta,
            rows_per_page: page as usize,
            ..Writing::default()
        });
        let tuning = ParquetTuning { step: 64, block: 1 };
        let memory = Memory::unlimited();
        let source = vec![MemorySource::new(file)];
        let options = ParquetOptions::default();
        let reader = open_parquet_tuned(source, &options, tuning, &memory).unwrap();
        let mut buffers = reader.buffers(&memory);
        let blocks = reader.blocks().unwrap();
        assert_eq!(blocks, 4, "with steps: {delta}");
        for block in 0..blocks {
            let each = |_: Edges<'_>| Ok::<_, BuildError>(());
            let tally = reader.read_block(block, &mut buffers, Say::All(None), each);
            let rows = tally.unwrap().rows();
            assert_eq!(
                rows,
                4 * u64::from(page),
                "block {block}, with steps: {delta}"
            );
        }
    }
}

/// A plan that has no sample counts as identifiers the values that both columns write out, those
/// of a dictionary once.
#[test]
fn a_plan_without_a_sample_counts_the_identifiers_of_both_columns() {
    let ids = |nodes: i64| (0..1_000).map(|row| Some(row % nodes)).collect();
    let table = Table {
        ids: TableIds::Int64(ids(300), ids(700)),
        weight: None,
        time: None,
        types: None,
        optional: false,
    };
    for (dictionary, named) in [(true, 300 + 700), (false, 2 * 1_000)] {
        let file = table.write(&Writing {
            dictionary,
            ..Writing::default()
        });
        let memory = Memory::unlimited();
        let source = vec![MemorySource::new(file)];
        let table = ParquetTable::open(source, &ParquetOptions::default(), &memory).unwrap();
        let sample = table.sample(0, &memory, &Silent).unwrap();
        assert_eq!(sample.nodes(), named, "with a dictionary: {dictionary}");
    }
}

/// Counts the questions of a build whether to stop, those of its reading and those after it,
/// and says so from question `last` on.
struct StopAtQuestion {
    last: usize,
    asked: [AtomicUsize; 2],
    building: AtomicBool,
}

impl Progress for StopAtQuestion {
    fn begin(&self, phase: BuildPhase, _: Option<u64>) {
        let building = phase == BuildPhase::Building;
        self.building.store(building, Ordering::Relaxed);
    }

    fn stopped(&self) -> bool {
        let building = usize::from(self.building.load(Ordering::Relaxed));
        self.asked[building].fetch_add(1, Ordering::Relaxed);
        let [reading, building] = self.asked.each_ref().map(|n| n.load(Ordering::Relaxed));
        reading + building >= self.last
    }
}

impl StopAtQuestion {
    fn at(last: usize) -> Self {
        Self {
            last,
            asked: Default::default(),
            building: AtomicBool::new(false),
        }
    }
}

/// A table of `files`, whose rows that are not valid are left out.
fn skipping(files: Vec<Vec<u8>>, node_files: usize) -> ParquetTable<Vec<MemorySource<Vec<u8>>>> {
    let options = ParquetOptions {
        on_invalid: OnInvalid::Skip,
        node_files,
        ..ParquetOptions::default()
    };
    let files = files.into_iter().map(MemorySource::new).collect();
    ParquetTable::open(files, &options, &Memory::unlimited()).unwrap()
}

/// A build asks at each batch whether to stop, each time that it goes over the rows: a block of
/// some bytes may have as many rows as a file can declare, and an interrupt does not wait for
/// its end.
#[test]
fn a_build_stops_inside_a_block_of_many_rows() {
    let table = skipping(vec![Crafted::constant(7, 1 << 21).bytes()], 0);
    assert_eq!(table.blocks().unwrap(), 1);
    let options = BuildOptions::new(GraphOptions::default(), NonZeroUsize::MIN);
    let build = |last| {
        let stop = StopAtQuestion::at(last);
        let result = built(&table, &options, (&BUILD_TUNING, 1 << 30), &stop);
        (result, stop.asked.map(AtomicUsize::into_inner))
    };
    // It has 64 batches: they are read for the identifiers, then for the edges, whose rows are
    // kept and gone over twice more.
    let (whole, [reading, building]) = build(usize::MAX);
    assert_eq!(whole.unwrap().1.rows, 1 << 21);
    assert!(reading >= 64 && building >= 3 * 64, "{reading}, {building}");
    for last in [10, reading + 10] {
        let (result, asked) = build(last);
        assert!(matches!(result, Err(BuildError::Stopped)), "{result:?}");
        assert_eq!(asked.iter().sum::<usize>(), last);
    }
}

/// The same for the rows that are not valid, of edges and of nodes, which no batch gives: it
/// fails when only a batch with a valid row asks.
#[test]
fn a_build_stops_inside_a_block_without_a_valid_row() {
    let nulls = |null_columns| Crafted {
        null_columns,
        ..Crafted::constant(7, 1 << 21)
    };
    let edges = Crafted::constant(7, 3).bytes();
    let options = BuildOptions::new(GraphOptions::default(), NonZeroUsize::MIN);
    for table in [
        skipping(vec![nulls(1).bytes()], 0),
        skipping(vec![nulls(2).bytes()], 0),
        skipping(vec![nulls(2).bytes(), edges], 1),
    ] {
        let build = |last| {
            let stop = StopAtQuestion::at(last);
            let result = built(&table, &options, (&BUILD_TUNING, 1 << 30), &stop);
            (result, stop.asked.map(AtomicUsize::into_inner))
        };
        let (whole, [reading, _]) = build(usize::MAX);
        let rejected = match whole {
            Err(BuildError::Parquet(ParquetError::InvalidRows(rows))) => rows.invalid_rows,
            whole => whole.unwrap().1.rejected,
        };
        assert_eq!(rejected, 1 << 21);
        assert!(reading >= 64, "{reading} questions");
        let (result, asked) = build(40);
        assert!(matches!(result, Err(BuildError::Stopped)), "{result:?}");
        assert_eq!(asked.iter().sum::<usize>(), 40);
    }
}

/// What a plan is made on is read in a bounded time: some bytes of a file may declare any number
/// of rows without a valid one, and of values as long as a page, one like the next. The questions
/// whether to stop count its batches, each of at most 2^15 rows or 1 MiB of text made: a sample
/// goes over 2^20 rows of a block, or 256 MiB of text, no more than three times. It fails when it
/// goes on until it has enough valid rows, when the text of rows that are not valid is not
/// counted, or that of the values of a dictionary, and when a stop waits for its end.
#[test]
fn a_plan_does_not_wait_for_valid_rows() {
    let nulls = Crafted {
        null_columns: 2,
        ..Crafted::constant(7, 1 << 24)
    };
    let long = |null_columns| Crafted {
        null_columns,
        ..Crafted::strings(repeated(1 << 16, 1 << 14), 1 << 14, 7)
    };
    let mut value = 2048_u32.to_le_bytes().to_vec();
    value.extend([b'a'; 2048]);
    let dictionary = Crafted {
        physical: 6,
        dictionary: Some((value, 1)),
        ..Crafted::constant(7, 1 << 20)
    };
    for (file, batches) in [(nulls, 32), (long(1), 257), (long(0), 129), (dictionary, 3)] {
        let table = skipping(vec![file.bytes()], 0);
        assert_eq!(table.blocks().unwrap(), 1);
        let sampled = |last| {
            let stop = StopAtQuestion::at(last);
            let sample = table.sample(u64::MAX, &Memory::unlimited(), &stop);
            (sample, stop.asked[0].load(Ordering::Relaxed))
        };
        let (sample, asked) = sampled(usize::MAX);
        assert_eq!(sample.unwrap().rows, u64::try_from(file.rows).unwrap());
        assert!(asked > 2 && asked <= 3 * batches, "{asked} of {batches}");
        let (sample, asked) = sampled(3);
        assert!(matches!(sample, Err(BuildError::Stopped)), "{sample:?}");
        assert_eq!(asked, 3);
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
        types: None,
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
/// also when one column alone has changed, and every identifier is still one of the first read;
/// and when only the dictionaries of its columns have, whose rows name the same positions.
#[test]
fn a_parquet_file_that_changes_while_it_is_read_is_refused() {
    for dictionary in [false, true] {
        let written = Writing {
            rows_per_group: 100,
            dictionary,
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
            let asked = ParquetOptions::default();
            let reader = ParquetTable::open(vec![source], &asked, &memory).unwrap();
            let options = BuildOptions::new(GraphOptions::default(), NonZeroUsize::MIN);
            let result = built(&reader, &options, (&BUILD_TUNING, 1 << 30), &flag);
            assert!(
                matches!(result, Err(BuildError::InputChanged)),
                "{result:?}"
            );
        }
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
    let reader = ParquetTable::open(vec![source], &ParquetOptions::default(), &memory).unwrap();
    let options = BuildOptions::new(GraphOptions::default(), NonZeroUsize::MIN);
    let result = built(&reader, &options, (&BUILD_TUNING, 1 << 30), &flag);
    assert!(
        matches!(result, Err(BuildError::InputChanged)),
        "{result:?}"
    );
}

/// What a Parquet table says of its blocks holds for each of them, in pages of a few rows and
/// in one page a row group: the batches that its pages end, and the problems of its invalid
/// rows. Every row has two identifiers of its own.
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
        types: None,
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
        let tuning = ParquetTuning {
            step: 5,
            block: 1 << 13,
        };
        let reader =
            open_parquet_tuned(vec![source], &options, tuning, &Memory::unlimited()).unwrap();
        let sizes = reader.block_sizes();
        assert_eq!(reader.ids_at_most(), 4_600);
        // A row group of short pages is more than one block.
        let blocks = reader.blocks().unwrap();
        assert!(
            if short { blocks > 3 } else { blocks == 3 },
            "{blocks} blocks"
        );
        let mut most = 0;
        for block in 0..blocks {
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
            most = most.max(problems.len());
            let names: usize = problems.iter().map(|p| p.column.capacity()).sum();
            let slot = problems.first().map_or(0, size_of_val);
            let held = widen(problems.capacity() * slot + names);
            assert!(held <= sizes.problems, "{held} bytes of problems");
            let full = tally.rows().div_ceil(sizes.batch_rows);
            assert!(!short || batches > full, "{batches} batches, {full} full");
            assert!(batches <= full + sizes.batches, "{batches} batches");
        }
        assert!(most >= 100, "{most} problems");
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
    let reader = ParquetTable::open(vec![source], &asked, &Memory::unlimited()).unwrap();
    let mut options = BuildOptions::new(GraphOptions::default(), NonZeroUsize::MIN);
    options.ids.kind = Some(KeyKind::Integers);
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
        types: None,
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
        let reader = ParquetTable::open(vec![source], &asked, &Memory::unlimited()).unwrap();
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
    options.ids.kind = Some(KeyKind::Integers);
    let report = build(OnInvalid::Skip, &options).unwrap();
    assert_eq!((report.rows, report.rejected, report.nodes), (5, 2, 4));
}
