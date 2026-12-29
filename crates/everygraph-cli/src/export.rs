// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `everygraph export GRAPH --out FILE [--topology-only]` (`docs/api-sketch.md`
//! § 5.1): the graph's edges as a table, `source` and `target`, in the format of
//! `FILE`'s extension. One row per stored edge, in graph order, so that the file read
//! again is the same graph: a pair that the input repeats has as many rows, and an
//! undirected pair is written from its smaller node. The edge columns stored with the
//! lists (a weight, a time) are not exported yet: the command says which it leaves out.
//! With `--topology-only` it leaves them and the repeated rows out on purpose, and prints
//! that the output is not anonymized.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use everygraph_core::{
    ByteSource, InsufficientBudget, Memory, MemoryKind, NodeId, ReadError, Reservation, widen,
};
use everygraph_format::adjacency::{Adjacency, AdjacencyEvents, Batch, DecodeError, FormatError};
use everygraph_format::container::{Provenance, Section};
use everygraph_host::message;
use everygraph_host::render::{MadeReport, left_out};
use everygraph_host::text::{command, option};
use everygraph_ingest::graph::{Graph, OpenError};
use everygraph_ingest::ids::{DictionaryError, IdColumnType, KeyKind};
use everygraph_ingest::text::{IdType, TextOptions, TextReader};
use everygraph_io::FileSource;
use everygraph_io::table::{Format, TableError, TableWriter};
use serde_json::json;

use crate::args::Common;
use crate::failure::{self, Failure, usage};
use crate::graph;
use crate::machine::{Limits, Machine};
use crate::output;
use crate::progress::{self, Lines, Phase};
use crate::render::{counted, size};
use crate::table;
use everygraph_host::table::Nodes;
use everygraph_ingest::native;

const HELP: &str = "\
Write the edges of a graph to a file, in the format of its extension.

Usage
  everygraph export GRAPH --out FILE [OPTIONS]

Options
  --out FILE            where the edges go: .parquet, .arrow, .csv or .json
  --topology-only       each connected pair once, without any property column; the
                        output is not anonymized: structure alone can identify
                        people
  --overwrite           replace FILE if it is in the way
  --memory SIZE         the memory budget, for example 8GB
  --threads N           the most threads to use
  --json                print the file document, with nothing around it
  --progress plain      progress as one line per finished phase, never redrawn
  -h, --help            this text

Short forms: -o for --out, -m for --memory, -t for --threads.
";

/// Pairs per batch written, and lists per batch decoded, at most.
const BATCH_ENTRIES: usize = 1 << 16;
/// The most bytes a batch's rows, as nodes and as identifiers, and what the writer
/// holds for one batch of them take, unless a batch of one row takes more: 64 MiB, a
/// fraction of any machine's memory, and thousands of rows of identifiers of a few
/// kilobytes. The buffer of the lists a batch decodes is not counted: it holds the
/// graph's largest list whole.
const BATCH_BYTES: u64 = 64 << 20;

/// What the command was asked.
#[derive(Debug, clap::Args)]
#[command(override_help = HELP)]
pub(crate) struct Args {
    #[arg(value_name = "GRAPH")]
    graph: PathBuf,
    #[arg(long)]
    topology_only: bool,
    #[command(flatten)]
    pub(crate) common: Common,
}

/// Runs the command; returns the exit status.
pub(crate) fn main(args: &Args) -> u8 {
    let outcome = if args.common.out.is_none() {
        Err(usage(
            "export needs --out FILE: the format follows its extension.".into(),
            "export",
        ))
    } else {
        run(&args.graph, &args.common, args.topology_only)
    };
    outcome.unwrap_or_else(|failure| failure.report(args.common.json))
}

fn run(path: &Path, common: &Common, topology: bool) -> Result<u8, Failure> {
    let started = Instant::now();
    let out = common.out.as_deref().unwrap_or(path);
    let format = table::format_of(out)?;
    failure::over_input(path, out)?;
    failure::can_write(out, common.overwrite)?;
    let machine = Machine::probe();
    let (budget, memory) = machine.accountant(common, machine.threads(common), path)?;
    let limits = (budget, machine.total());
    let graph = graph::open(path, &memory, limits)?;
    let nodes = Nodes::new(graph::dictionary(&graph, path, &memory, limits)?);
    let record =
        (graph.container().graph_record()).map_err(|e| graph::container_error(path, &e))?;
    names_come_back(&graph, &nodes, &record, (path, format))?;
    if topology {
        let _ = writeln!(
            io::stderr(),
            "The output is not anonymized: structure alone can identify people."
        );
    }
    let data = graph.data().map_err(|e| graph::container_error(path, &e))?;
    let lists = data.data_part();
    let adjacency = Adjacency::of(graph.index(), lists).map_err(|e| failure::corrupt(path, &e))?;
    let events = if topology {
        None
    } else {
        graph.events(&memory).map_err(|e| match e {
            OpenError::Budget(refused) => failure::memory("Opening the events", limits, &refused),
            other => graph::open_error(path, other, limits),
        })?
    };
    // Every list is read once; an undirected graph writes about half of its entries.
    let style = crate::render::stderr().progress(common.plain());
    let lines = Lines::of_bytes(style, lists.len());
    let total = match topology {
        true => pairs_of(&graph, &memory),
        false => graph.edges(),
    };
    lines.start(Phase::told("writing", "rows", Some(total)));
    let mut rows = 0_u64;
    let schema = [
        ("source", nodes.file_type(false)),
        ("target", nodes.file_type(false)),
    ];
    let refused = |e: &InsufficientBudget| failure::memory("The export", limits, e);
    let failed = table::not_written(out, &refused);
    let written =
        everygraph_host::table::write((out, format), (&memory, &failed), &schema, |writer| {
            rows = edges(
                (&adjacency, events.as_ref().map(|(events, _)| events)),
                graph.directed(),
                &nodes,
                (&memory, limits),
                (writer, format, &failed),
                (path, &lines),
            )?;
            Ok(())
        })?;
    lines.done("writing", &counted(rows, "row", "rows"));

    let built = |key: &str| record.parameters.get(key).and_then(|n| n.parse().ok());
    let columns = graph.edge_columns();
    let alone: u64 = built("counts.isolates").unwrap_or(0);
    // The rows that the build summed into their pair, and those of a pair written once.
    let repeated = graph.edges() + built("counts.merged").unwrap_or(0) - rows;
    let seconds = started.elapsed().as_secs_f64();
    let made = MadeReport {
        facts: vec![size(written), counted(rows, "edge", "edges")],
        seconds,
        read_again: match format {
            Format::Csv | Format::Parquet => {
                let ids = nodes.dictionary().column();
                read_again(&graph, ids, &record, (out, format, &memory))
            }
            // `ingest` reads no file of these.
            Format::Arrow | Format::Json => None,
        },
        left_out: left_out(&columns, alone, repeated),
        ..MadeReport::default()
    };
    progress::made(out, made);
    if common.json {
        let job = native::job_id(&[
            "export",
            &native::canonical(path).display().to_string(),
            &native::canonical(out).display().to_string(),
            &topology.to_string(),
        ]);
        let doc = json!({
            "schema": 1,
            "job": job,
            "operation": "export",
            "made": {"path": out.display().to_string(), "kind": "file", "bytes": written},
            "counts": {"rows": rows},
            "dropped": {},
            "left_out": {"columns": columns, "nodes": alone, "rows": repeated},
            "kept": [],
            "elapsed_seconds": seconds,
        });
        output::document(&doc).map_err(|failure| failure.written(out))?;
    }
    Ok(0)
}

/// Refuses, before the work, a graph with names that the file cannot give back. A table holds
/// text in UTF-8, and two names that are not could be written as one; a CSV file with a NUL
/// byte is read as no text. The names are read unless the `record` counts none that is not
/// UTF-8 and the `format` holds a NUL byte: a graph built before that count has none.
fn names_come_back<S: everygraph_core::ByteSource + Sync>(
    graph: &Graph<S>,
    nodes: &Nodes<'_, Section<'_, S>>,
    record: &Provenance,
    (path, format): (&Path, Format),
) -> Result<(), Failure> {
    let dictionary = nodes.dictionary();
    // The names of the other kinds are written in digits and letters.
    let any_bytes = matches!(dictionary.kind(), KeyKind::Bytes | KeyKind::Fixed { .. });
    let are_text = (record.parameters.get("counts.not_utf8")).is_some_and(|n| n == "0");
    let csv = matches!(format, Format::Csv);
    if !any_bytes || are_text && !csv {
        return Ok(());
    }
    let (mut name, mut not_text, mut with_nul) = (Vec::new(), (0, None), (0, None));
    for id in 0..graph.nodes() {
        (dictionary.normalized_key(NodeId::new(id), &mut name))
            .map_err(|e| graph::dictionary_error(path, &e))?;
        let (count, first) = if !are_text && std::str::from_utf8(&name).is_err() {
            &mut not_text
        } else if csv && name.contains(&0) {
            &mut with_nul
        } else {
            continue;
        };
        *count += 1;
        first.get_or_insert_with(|| name.clone());
    }
    let file = path.display().to_string();
    let message = match (not_text, with_nul) {
        ((count, Some(first)), _) => {
            let input = record.inputs.first().map_or("FILE", |input| &input.name);
            message::names_not_utf8(&file, input, &first, count)
        }
        (_, (count, Some(first))) => message::names_with_nul(&file, &first, count),
        _ => return Ok(()),
    };
    Err((Failure::of_class(message).about(path)).on_existing_file())
}

/// The command that reads `out`, the edges of `graph` in `format`, as the same graph; `None`
/// when an ingest without options does.
///
/// The names `source` and `target` say that the edges have a direction, and an ingest drops
/// the loops. How the identifiers are read, the types of Parquet say, and of a text its first
/// rows, so the reader is asked; an option that it might not need is named when it does not
/// answer in `memory`. Where the graph that an ingest writes by itself has a file in its way,
/// which may be `graph`, the command names a free one.
fn read_again<S: everygraph_core::ByteSource + Sync>(
    graph: &Graph<S>,
    ids: IdColumnType,
    record: &Provenance,
    (out, format, memory): (&Path, Format, &Memory),
) -> Option<String> {
    let loops = graph.stats(memory).ok().and_then(|s| s.lists);
    let keep = record
        .parameters
        .get("self_loops")
        .is_some_and(|l| l == "keep");
    let ids = match ids {
        IdColumnType::UInt { .. } => IdType::Integer,
        IdColumnType::Int { .. } => IdType::Signed,
        _ => IdType::String,
    };
    let understood = matches!(format, Format::Parquet)
        || FileSource::open(out).is_ok_and(|text| {
            TextReader::open_within(text, &TextOptions::default(), memory)
                .is_ok_and(|reader| reader.layout().ids == ids)
        });
    let options = [
        (!graph.directed()).then(|| "--undirected".to_owned()),
        (keep && loops.is_none_or(|l| l.loops > 0)).then(|| "--self-loops keep".to_owned()),
        (!understood).then(|| option("ids", ids.name())),
        free_output(out).map(|free| option("out", &free.display().to_string())),
    ];
    let options: Vec<&str> = options.iter().flatten().map(String::as_str).collect();
    let file = out.display().to_string();
    (!options.is_empty()).then(|| command("ingest", &file, &options))
}

/// A name that no file has for the graph of the table `out`; `None` when the one that an
/// ingest gives it is free.
fn free_output(out: &Path) -> Option<PathBuf> {
    let own = native::default_output(out);
    let taken = |path: &Path| path.symlink_metadata().is_ok();
    let stem = own.file_stem().unwrap_or_default().to_string_lossy();
    let mut others = (2_u64..).map(|i| own.with_file_name(format!("{stem}-{i}.eg")));
    taken(&own).then(|| others.find(|path| !taken(path)))?
}

/// Writes every edge of `adjacency` to `writer`, a table in `format`; returns how many: a
/// row for each of the `events` of a pair, or one for each pair without them. On an
/// undirected graph each pair is in both lists and is written from its smaller node.
///
/// A batch decodes the lists of [`batch_pairs`] nodes, and the rows go to `writer` that
/// many at a time: the file is the same at any budget and thread count. Before any row
/// is written, `memory` reserves, within `limits`, the rows, as pairs of nodes and as
/// their identifiers, the batch's buffer, which holds the graph's largest list whole,
/// and what the writer holds for every batch; a budget that cannot hold them is refused
/// before a row is written, with the least budget that holds them. The writer then
/// reserves its part itself. `lines` hears of the rows as they are written.
fn edges<S: ByteSource>(
    (adjacency, events): (&Adjacency<'_>, Option<&AdjacencyEvents<'_>>),
    directed: bool,
    nodes: &Nodes<'_, S>,
    (memory, limits): (&Memory, Limits),
    (writer, format, failed): (&mut TableWriter, Format, &dyn Fn(TableError) -> Failure),
    (path, lines): (&Path, &Lines),
) -> Result<u64, Failure> {
    let index = adjacency.index();
    let n = index.nodes();
    let corrupt = |e| graph::dictionary_error(path, &e);
    let refused = |e| failure::memory("The export", limits, &e);
    let stored = events.map_or(index.entries(), AdjacencyEvents::events);
    let all = usize::try_from(stored).unwrap_or(usize::MAX);
    let largest = index.degrees(0..n).max().map_or(0, |d| d as usize);
    // A batch never holds more rows than the lists have edges.
    let holds = |rows: usize| Ok(rows_bytes(nodes, rows.min(all))? + lists_bytes(rows, largest));
    let most = batch_pairs(nodes, format, &holds, memory.available()).map_err(corrupt)?;
    let capacity = most.min(all);
    let held_bytes = holds(most).map_err(corrupt)?;
    let longest = nodes.longest().map_err(corrupt)?;
    // Every edge of the lists counted as a row: an undirected graph writes about half of
    // them, how many its loops alone say, which only a decode finds.
    let written = format.bound(&[nodes.file_type(false); 2], stored, most, longest) - file_buffer();
    // Declared first, the reservation is released after what it covers is freed.
    let mut held = Reservation::empty(memory, "export batch", MemoryKind::Anonymous);
    held.try_resize(held_bytes + written).map_err(refused)?;
    // The writer's part, checked with the rest, is reserved by the writer.
    held.shrink(written);
    let mut batch = Batch::default();
    batch.reserve(Batch::entries_for(most.max(largest)), most);
    let (mut sources, mut targets) = (Vec::with_capacity(capacity), Vec::with_capacity(capacity));
    let mut rows = 0;
    let mut flush = |sources: &mut Vec<Option<u32>>, targets: &mut Vec<Option<u32>>| {
        let s = nodes.ids(sources.iter().copied()).map_err(corrupt)?;
        let t = nodes.ids(targets.iter().copied()).map_err(corrupt)?;
        writer.write(&[s.values(), t.values()]).map_err(failed)?;
        rows += sources.len() as u64;
        lines.advance(sources.len() as u64);
        sources.clear();
        targets.clear();
        Ok::<(), Failure>(())
    };
    // The rows of each entry of the lists, in the order that they are decoded.
    let mut repeats = events
        .map(|events| events.multiplicities_from(0))
        .transpose()
        .map_err(|e| failure::corrupt(path, &e))?;
    let lists = u32::try_from(most).expect("at most 2^16");
    let mut next = 0;
    while next < n {
        let range = next..n.min(next.saturating_add(lists));
        next = adjacency
            .decode_nodes(range, most, &mut batch)
            .map_err(|e| match e {
                DecodeError::Damaged { section } => {
                    graph::read_error(path, &ReadError::Damaged { section })
                }
                e => failure::corrupt(path, &e),
            })?;
        for list in batch.iter() {
            let u = list.node;
            for &v in list.targets {
                let mut left = match &mut repeats {
                    Some(repeats) => repeats.next().ok_or_else(|| {
                        failure::corrupt(path, &FormatError::Invalid("events that end early"))
                    })?,
                    None => 1,
                };
                if !directed && u.get() > v {
                    continue;
                }
                // A pair of more rows than a batch goes over several.
                while left > 0 {
                    let room = most - sources.len();
                    let fits = usize::try_from(left).map_or(room, |left| left.min(room));
                    sources.extend(std::iter::repeat_n(Some(u.get()), fits));
                    targets.extend(std::iter::repeat_n(Some(v), fits));
                    left -= widen(fits);
                    if sources.len() == most {
                        flush(&mut sources, &mut targets)?;
                    }
                }
            }
        }
    }
    flush(&mut sources, &mut targets)?;
    Ok(rows)
}

/// The connected pairs of `graph`: every entry, or, of an undirected graph, one for the two
/// entries of a pair, which are one in a loop. Only for its progress: a file
/// whose loops are not known counts as one without.
fn pairs_of<S: everygraph_core::ByteSource + Sync>(graph: &Graph<S>, memory: &Memory) -> u64 {
    let entries = graph.index().entries();
    if graph.directed() {
        return entries;
    }
    let lists = graph.stats(memory).ok().and_then(|s| s.lists);
    (entries + lists.map_or(0, |l| l.loops)).div_ceil(2)
}

/// Bytes `rows` pairs hold, as nodes and as their identifiers.
fn rows_bytes<S: everygraph_core::ByteSource>(
    nodes: &Nodes<'_, S>,
    rows: usize,
) -> Result<u64, DictionaryError> {
    Ok(2 * widen(rows * size_of::<Option<u32>>()) + 2 * nodes.ids_bytes(rows)?)
}

/// The writer's file buffer, which `TableWriter::create` reserves before a batch: the
/// bound of a CSV table, which holds nothing else.
fn file_buffer() -> u64 {
    Format::Csv.bound(&[], 0, 0, 0)
}

/// Bytes of the buffer of a batch that decodes `lists` lists, the largest of `largest`
/// entries.
fn lists_bytes(lists: usize, largest: usize) -> u64 {
    Batch::bytes_for(widen(Batch::entries_for(lists.max(largest))), lists)
}

/// The pairs of a batch, written to a table in `format`: [`BATCH_ENTRIES`], halved while
/// their rows and what the writer holds for one batch of them take more than
/// [`BATCH_BYTES`]; at least one. For Arrow and Parquet, whose files the batch shapes,
/// it depends on the identifiers' type and the longest of them alone. A CSV or JSON
/// file is the same at any batch, so there it is also halved while what a batch of it
/// holds (`holds`) passes `room`, the budget left.
fn batch_pairs<S: everygraph_core::ByteSource>(
    nodes: &Nodes<'_, S>,
    format: Format,
    holds: &dyn Fn(usize) -> Result<u64, DictionaryError>,
    room: u64,
) -> Result<usize, DictionaryError> {
    let longest = nodes.longest()?;
    let columns = [nodes.file_type(false); 2];
    let capped = |rows: usize| -> Result<bool, DictionaryError> {
        let writer = format.bound(&columns, widen(rows), rows, longest);
        Ok(rows_bytes(nodes, rows)? + writer - file_buffer() > BATCH_BYTES)
    };
    let shaped = matches!(format, Format::Arrow | Format::Parquet);
    let mut rows = BATCH_ENTRIES;
    while rows > 1 && (capped(rows)? || !shaped && holds(rows)? > room) {
        rows /= 2;
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::path::Path;

    use everygraph_core::{Memory, untracked, widen};
    use everygraph_format::adjacency::{Adjacency, Batch};
    use everygraph_io::table::{Format, TableError};
    use serde_json::Value;

    use crate::args::{self, Command};
    use crate::progress::tests::{PIPED, done};
    use crate::progress::{Lines, Phase};
    use crate::table::tests::{RESOLUTION, Scratch, cycle, ingested, long};
    use everygraph_host::table::{self, Nodes};

    /// What the export of `graph` to `out` in a budget of `budget` bytes on `threads` is asked.
    fn asked(graph: &Path, out: &Path, budget: u64, threads: usize) -> super::Args {
        let line: Vec<OsString> = [graph.as_os_str(), "--out".as_ref(), out.as_os_str()]
            .into_iter()
            .map(OsString::from)
            .chain(["--overwrite", "--threads", &threads.to_string(), "--memory"].map(Into::into))
            .chain([budget.to_string().into()])
            .collect();
        let line: Vec<OsString> = std::iter::once("export".into()).chain(line).collect();
        let Ok(Ok(Command::Export(export))) = args::parse(&line) else {
            panic!("not an export");
        };
        export
    }

    /// The export that is [`asked`]: its exit status or its failure's document. It allocates
    /// no more beyond its ledger than the counted allocator's resolution.
    fn export(graph: &Path, out: &Path, budget: u64, threads: usize) -> Result<u8, Value> {
        let export = asked(graph, out, budget, threads);
        let measure = untracked::Measure::start();
        let status = super::run(&export.graph, &export.common, export.topology_only);
        let beyond = measure.peak().unwrap();
        assert!(
            beyond <= RESOLUTION,
            "{out:?}: {beyond} bytes beyond the ledger"
        );
        status.map_err(|failure| failure.document())
    }

    /// The export of `graph` to a file `name` on one thread runs at the budget its
    /// refusals name, each the least that their step needs, and not two bytes below (the
    /// share of a budget that its page tables take rounds up), where its batch is refused;
    /// and writes the same bytes there as on 16 threads in a budget of 1 GB. Returns that
    /// budget, and what the batch asked below it.
    fn the_same_at_its_smallest_budget(dir: &Path, graph: &Path, name: &str) -> (u64, u64) {
        let whole = dir.join(format!("whole-{name}"));
        assert_eq!(export(graph, &whole, 1 << 30, 16), Ok(0), "{name}");
        let out = dir.join(name);
        let mut budget = 1;
        let mut step = Value::Null;
        for _ in 0..64 {
            match export(graph, &out, budget, 1) {
                Ok(status) => {
                    assert_eq!(status, 0);
                    break;
                }
                Err(refused) => {
                    budget = refused["ways_forward"][0]["needs_bytes"].as_u64().unwrap();
                    step = refused["step"].clone();
                }
            }
        }
        assert_eq!(step, "export batch", "{name}");
        let below = export(graph, &out, budget - 2, 1).unwrap_err();
        assert_eq!(below["step"], "export batch", "{name}: {below}");
        let asked = below["needs_bytes"].as_u64().unwrap();
        assert_eq!(export(graph, &out, budget, 1), Ok(0), "{name}");
        assert!(
            std::fs::read(&out).unwrap() == std::fs::read(&whole).unwrap(),
            "{name}: another file"
        );
        (budget, asked)
    }

    /// Bytes a batch of one row holds on `graph`, whose largest list has `largest`
    /// entries: what a CSV or JSON export reserves at its smallest budget.
    fn one_row(graph: &Path, largest: usize) -> u64 {
        let memory = Memory::unlimited();
        let file = crate::graph::open(graph, &memory, (u64::MAX, None)).unwrap();
        let nodes = Nodes::new(file.dictionary(&memory).unwrap());
        super::rows_bytes(&nodes, 1).unwrap() + super::lists_bytes(1, largest)
    }

    /// The rows that an export tells its line are the rows that it writes, and as many as
    /// it said before: a loop is one entry of its list in either kind of graph.
    #[test]
    fn an_export_counts_the_rows_that_it_writes() {
        let dir = Scratch::new("export-rows");
        for directed in [true, false] {
            let name = if directed { "directed" } else { "undirected" };
            let ring = (0..40_000).map(|i| format!("{i} {}\n", (i + 1) % 40_000));
            let loops = (0..9_999).map(|i| format!("{i} {i}\n"));
            let text: String = ring.chain(loops).collect();
            let path = ingested(&dir, name, &text, directed);
            let memory = Memory::unlimited();
            let limits = (u64::MAX, None);
            let graph = crate::graph::open(&path, &memory, limits).unwrap();
            let nodes = Nodes::new(graph.dictionary(&memory).unwrap());
            let data = graph.data().unwrap();
            let bytes = everygraph_core::ByteSource::as_slice(&data).unwrap();
            let adjacency = Adjacency::new(graph.index(), bytes).unwrap();
            let total = super::pairs_of(&graph, &memory);
            assert_eq!(total, graph.edges());
            let lines = Lines::new(PIPED, false);
            lines.start(Phase::told("writing", "rows", Some(total)));
            let id = nodes.file_type(false);
            let failed = |e: TableError| -> crate::failure::Failure { panic!("{e:?}") };
            let mut rows = 0;
            table::write(
                (&dir.join("g.csv"), Format::Csv),
                (&memory, &failed),
                &[("source", id), ("target", id)],
                |writer| {
                    rows = super::edges(
                        (&adjacency, None),
                        directed,
                        &nodes,
                        (&memory, limits),
                        (writer, Format::Csv, &failed),
                        (&path, &lines),
                    )?;
                    Ok(())
                },
            )
            .unwrap();
            assert_eq!((rows, total), (49_999, 49_999));
            assert_eq!(done(&lines), Some(49_999.0));
        }
    }

    /// What an export says of `graph` for a record without the entries `without`, as one of an
    /// older build, whose identifiers it calls `integer`: whether its names come back, and the
    /// command that reads `out` as the same graph.
    fn of_an_older_build(graph: &Path, out: &Path, without: &[&str]) -> (bool, Option<String>) {
        let memory = Memory::unlimited();
        let limits = (u64::MAX, None);
        let graph_file = crate::graph::open(graph, &memory, limits).unwrap();
        let nodes = Nodes::new(graph_file.dictionary(&memory).unwrap());
        let mut record = graph_file.container().graph_record().unwrap();
        for key in without {
            assert!(record.parameters.remove(*key).is_some(), "{key}");
        }
        (record.parameters).insert("ids".to_owned(), "integer".to_owned());
        let named = super::names_come_back(&graph_file, &nodes, &record, (graph, Format::Csv));
        let ids = nodes.dictionary().column();
        let again = super::read_again(&graph_file, ids, &record, (out, Format::Csv, &memory));
        (named.is_ok(), again)
    }

    /// A graph file says by itself what its record leaves out or says in an older word: names
    /// that are not UTF-8 are found without their count, not among identifiers that are kept
    /// as numbers, and the type of the integers comes from the dictionary.
    #[test]
    fn the_file_of_an_older_build_is_exported_as_the_same_graph() {
        let dir = Scratch::new("export-older");
        let hashes = "0xff00ff00ff00ff00 0xfe00ff00ff00ff00\n";
        for (name, text, comes_back, option) in [
            ("latin", &b"\xe9a \xe8a\n\xe9a b\n"[..], false, None),
            ("text", b"a b\n", true, None),
            ("hashes", hashes.as_bytes(), true, None),
            ("unsigned", b"1 2\n2 3\n", true, None),
            ("signed", b"-1 2\n2 3\n", true, None),
            ("asked", b"1 2\n2 3\n", true, Some("--ids int64")),
        ] {
            let path = dir.join(format!("{name}.txt"));
            std::fs::write(&path, text).unwrap();
            let graph = dir.join(format!("{name}.eg"));
            let (given, out) = (
                path.display().to_string(),
                dir.join(format!("{name}-out.csv")),
            );
            // Its rows alone say `uint64`.
            let ids = if name == "asked" { "int64" } else { "auto" };
            let line: Vec<OsString> = [
                "ingest",
                &given,
                "--directed",
                "--ids",
                ids,
                "--threads",
                "1",
            ]
            .map(Into::into)
            .into();
            let Ok(Ok(Command::Ingest(ingest))) = args::parse(&line) else {
                panic!("not an ingest");
            };
            assert_eq!(crate::ingest::main(&ingest), 0);
            if comes_back {
                let export = asked(&graph, &out, 1 << 30, 1);
                let status = super::run(&export.graph, &export.common, export.topology_only);
                assert_eq!(status.ok(), Some(0));
            }
            let (named, again) = of_an_older_build(&graph, &out, &["counts.not_utf8"]);
            assert_eq!(named, comes_back, "{name}");
            let command =
                option.map(|o| super::command("ingest", &out.display().to_string(), &[o]));
            assert!(!comes_back || again == command, "{name}: {again:?}");
        }
    }

    /// What a batch reserves for the lists it decodes is what its buffer holds.
    #[test]
    fn a_batch_s_lists_are_reserved_as_held() {
        for (lists, largest) in [(1, 0), (1, 300_000), (1 << 16, 2), (1 << 10, 1 << 20)] {
            let mut batch = Batch::default();
            batch.reserve(Batch::entries_for(lists.max(largest)), lists);
            assert_eq!(
                super::lists_bytes(lists, largest),
                widen(batch.heap_bytes()),
                "{lists} lists, {largest}"
            );
        }
    }

    /// An export holds what it reserves, and its file does not depend on the budget or
    /// the threads. A budget two bytes below the one its refusal names is refused, so the
    /// reservation holds its rows, the buffer of the largest list and the writer's
    /// bound, no more. Pairs of identifiers of 4,000 bytes, on a directed graph, whose
    /// two columns differ, and an undirected one: a batch's rows and what the writer
    /// holds for it take at most 64 MiB in each format, and twice its rows more; a CSV
    /// or JSON export, whose file the batch does not shape, takes a smaller batch where
    /// the budget asks it to and runs where a Parquet export, whose batch follows from
    /// the graph alone, is refused; at its smallest budget its batch is one row. A star
    /// of 300,000 leaves has a list longer than a batch, written in every format in
    /// more than one batch, and so has a pair that the input repeats 200,000 times.
    #[test]
    fn an_export_holds_its_rows_in_its_budget() {
        let dir = Scratch::new("export");
        for directed in [true, false] {
            let name = if directed { "directed" } else { "undirected" };
            let graph = cycle(&dir, name, (2_000, directed), long);
            let largest = if directed { 1 } else { 2 };
            let smallest = ["csv", "json"].map(|f| {
                let (budget, asked) =
                    the_same_at_its_smallest_budget(&dir, &graph, &format!("{name}.{f}"));
                assert_eq!(asked, one_row(&graph, largest), "{name}.{f}");
                budget
            });
            let parquet = dir.join(format!("{name}.parquet"));
            let refused = export(&graph, &parquet, smallest[0].max(smallest[1]), 1).unwrap_err();
            assert_eq!(refused["step"], "export batch", "{name}: {refused}");
            let memory = Memory::unlimited();
            let file = crate::graph::open(&graph, &memory, (u64::MAX, None)).unwrap();
            let nodes = Nodes::new(file.dictionary(&memory).unwrap());
            let columns = [nodes.file_type(false); 2];
            let longest = nodes.longest().unwrap();
            for format in [Format::Csv, Format::Json, Format::Arrow, Format::Parquet] {
                let bytes = |rows: usize| {
                    let writer = format.bound(&columns, widen(rows), rows, longest);
                    super::rows_bytes(&nodes, rows).unwrap() + writer
                        - Format::Csv.bound(&[], 0, 0, 0)
                };
                let most = super::batch_pairs(&nodes, format, &|_| Ok(0), u64::MAX).unwrap();
                assert!(
                    most >= 1 << 10 && bytes(most) <= super::BATCH_BYTES,
                    "{format:?}: {most}"
                );
                assert!(bytes(2 * most) > super::BATCH_BYTES, "{format:?}: {most}");
                let tight = super::batch_pairs(&nodes, format, &|rows| Ok(widen(rows)), 1);
                let shaped = matches!(format, Format::Arrow | Format::Parquet);
                assert_eq!(tight.unwrap(), if shaped { most } else { 1 }, "{format:?}");
            }
        }
        // A pair of more rows than a batch holds, beside others.
        for (directed, name) in [(true, "repeated"), (false, "repeated-pairs")] {
            let line = |i| format!("0 {}\n", 1 + i / 199_990);
            // The text is freed before an export is measured.
            let graph = ingested(
                &dir,
                name,
                &(0..200_000).map(line).collect::<String>(),
                directed,
            );
            for format in ["arrow", "parquet", "csv", "json"] {
                the_same_at_its_smallest_budget(&dir, &graph, &format!("{name}.{format}"));
            }
            let csv = std::fs::read_to_string(dir.join(format!("{name}.csv"))).unwrap();
            let mut rows = csv.lines().skip(1).fuse();
            assert_eq!(
                rows.by_ref().take(199_990).filter(|&r| r == "0,1").count(),
                199_990
            );
            assert_eq!(rows.filter(|&r| r == "0,2").count(), 10);
        }
        let leaves = 300_000;
        let text: String = (1..=leaves).map(|i| format!("0 {i}\n")).collect();
        std::fs::write(dir.join("star.txt"), text).unwrap();
        let line: Vec<OsString> = ["ingest", &dir.join("star.txt").display().to_string()]
            .into_iter()
            .chain(["--directed", "--threads", "1"])
            .map(Into::into)
            .collect();
        let Ok(Ok(Command::Ingest(ingest))) = args::parse(&line) else {
            panic!("not an ingest");
        };
        assert_eq!(crate::ingest::main(&ingest), 0);
        let star = dir.join("star.eg");
        for name in ["star.arrow", "star.parquet", "star.csv", "star.json"] {
            let (_, asked) = the_same_at_its_smallest_budget(&dir, &star, name);
            if !name.ends_with("arrow") && !name.ends_with("parquet") {
                assert_eq!(asked, one_row(&star, leaves), "{name}");
            }
        }
    }
}
