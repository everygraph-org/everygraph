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
use std::sync::Arc;
use std::time::Instant;

use everygraph_core::{
    Budget, ByteSource, FileBytes, InsufficientBudget, Memory, MemoryKind, NodeId, ReadError, widen,
};
use everygraph_engine::planner::{Before, Fixed};
use everygraph_format::adjacency::{Adjacency, AdjacencyEvents, Batch, DecodeError, FormatError};
use everygraph_format::container::{Container, Provenance, Section};
use everygraph_host::Opens;
use everygraph_host::message;
use everygraph_host::render::{MadeReport, left_out};
use everygraph_host::text::{command, option};
use everygraph_ingest::graph::{Graph, OpenError, Recorded, stated};
use everygraph_ingest::ids::{Dictionary, IdColumnType, KeyKind, Named};
use everygraph_ingest::text::{IdType, TextOptions, TextReader};
use everygraph_io::table::{Format, TableError, TableWriter, Type};
use everygraph_io::{FileSource, MmapSource};
use serde_json::{Value, json};

use crate::args::Common;
use crate::failure::{self, Failure, usage};
use crate::graph;
use crate::machine::{Budgeted, Limits, Machine};
use crate::output;
use crate::progress::{self, Lines, Phase};
use crate::render::{counted, size};
use crate::table;
use everygraph_host::table::{IdForm, Nodes};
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
  --json                print the file document, with nothing around it
  --progress plain      progress as one line per finished phase, never redrawn
  -h, --help            this text

Short forms: -o for --out, -m for --memory.
";

/// Pairs per batch written, and lists per batch decoded, at most.
const BATCH_ENTRIES: usize = 1 << 16;
/// Those of a batch that the budget cuts: a graph of integers takes some tens of kilobytes
/// for it, and a row more than one of its own would.
const LEAST_ENTRIES: usize = 1 << 10;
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
    failure::can_write("export", out, common.overwrite)?;
    let asked = Machine::probe().budget(common.memory.as_ref());
    let asked = asked.map_err(Failure::on_existing_file)?;
    let limits = asked.limits();
    let (graph, budget) = open(path, &asked, (topology, format))?;
    let memory = Memory::from(Arc::clone(&budget));
    let nodes = Nodes::new(graph::dictionary(&graph, path, &memory, limits)?);
    let record =
        (graph.container().graph_record()).map_err(|e| graph::container_error(path, &e))?;
    names_come_back(&nodes, &record, (path, format, limits))?;
    if topology {
        let _ = writeln!(
            io::stderr(),
            "The output is not anonymized: structure alone can identify people."
        );
    }
    let data = graph.data().map_err(|e| graph::container_error(path, &e))?;
    let data_part = data.data_part();
    let adjacency =
        Adjacency::of(graph.index(), data_part).map_err(|e| failure::corrupt(path, &e))?;
    let events = if topology {
        None
    } else {
        graph.events(&memory).map_err(|e| match e {
            OpenError::Budget(refused) => graph::past_opening(limits, refused),
            other => graph::open_error(path, other, limits),
        })?
    };
    let events = events.as_ref().map(|(events, _)| events);
    let ids = nodes.form().map_err(|e| graph::unread(path, limits, e))?;
    let lists = Lists::of(&adjacency, events, ids, format);
    let batch = lists.batch(memory.available());
    let total = match topology {
        true => pairs_of(&graph, &memory),
        false => graph.edges(),
    };
    let (least, most) = lists.file_bytes(total, batch.lists);
    failure::room("export", out, least, most)?;
    // All that the export holds beside its open graph is counted before a row is written.
    let needs = lists.needs(budget.used(), graph.container());
    if let Some(refused) = asked.refusal(&needs, path) {
        return Err(refused);
    }
    // Every list is read once; an undirected graph writes about half of its entries.
    let lines = Lines::of_bytes(common, data_part.len());
    lines.start(Phase::told("writing", "rows", Some(total)));
    let mut rows = 0_u64;
    let schema = ends(&ids);
    let refused = |e: &InsufficientBudget| past_plan(limits, e);
    let failed = table::not_written("export", out, &refused);
    let written =
        everygraph_host::table::write((out, format, &[]), (&memory, &failed), &schema, |writer| {
            rows = edges(
                (&adjacency, events),
                graph.directed(),
                &nodes,
                (&batch, &memory, limits),
                (writer, &failed),
                (path, &lines),
            )?;
            Ok(())
        })?;
    lines.done("writing", &counted(rows, "row", "rows"));

    let counted_at_build =
        |key: &str| (record.parameters.get(key)).map_or(0, |n| n.parse().unwrap_or(0));
    let made = Made {
        at: (path, out),
        topology,
        bytes: written,
        rows,
        columns: graph.edge_columns(),
        alone: counted_at_build("counts.isolates"),
        repeated: graph.edges() + counted_at_build("counts.merged") - rows,
        seconds: started.elapsed().as_secs_f64(),
    };
    let again = match format {
        Format::Csv | Format::Parquet => {
            read_again(&graph, nodes.dictionary(), &record, (out, format, &memory))
        }
        // `ingest` reads no file of these.
        Format::Arrow | Format::Json => None,
    };
    progress::made(out, made.report(again));
    if common.json {
        output::document(&made.document()).map_err(|failure| failure.written(out))?;
    }
    Ok(0)
}

/// The table once it is written.
struct Made<'a> {
    /// The paths of the graph and of the table.
    at: (&'a Path, &'a Path),
    topology: bool,
    bytes: u64,
    rows: u64,
    /// The columns of the edges that it leaves out.
    columns: Vec<&'a str>,
    /// The nodes with no edge, which it leaves out.
    alone: u64,
    /// The rows that the build summed into their pair, and those of a pair written once.
    repeated: u64,
    seconds: f64,
}

impl Made<'_> {
    /// What the result block says of it, with the call that reads it `again`.
    fn report(&self, again: Option<String>) -> MadeReport {
        MadeReport {
            facts: vec![size(self.bytes), counted(self.rows, "edge", "edges")],
            seconds: self.seconds,
            read_again: again,
            left_out: left_out(&self.columns, self.alone, self.repeated),
            ..MadeReport::default()
        }
    }

    /// The file document.
    fn document(&self) -> Value {
        let (path, out) = self.at;
        let job = native::job_id(&[
            "export",
            &native::canonical(path).display().to_string(),
            &native::canonical(out).display().to_string(),
            &self.topology.to_string(),
        ]);
        let made = out.display().to_string();
        let (columns, alone, repeated) = (&self.columns, self.alone, self.repeated);
        json!({
            "schema": 1,
            "job": job,
            "operation": "export",
            "made": {"path": made, "kind": "file", "bytes": self.bytes},
            "counts": {"rows": self.rows},
            "dropped": {},
            "left_out": {"columns": columns, "nodes": alone, "rows": repeated},
            "kept": [],
            "elapsed_seconds": self.seconds,
        })
    }
}

/// The columns of a table of edges, with their types.
fn ends(ids: &IdForm) -> Vec<(String, Type)> {
    let columns = ["source", "target"].map(|end| ids.columns(end, false));
    columns.into_iter().flatten().collect()
}

/// What an export holds of the graph `file` through the system: all of it, for it reads every
/// list in its map.
fn files<S: ByteSource>(file: &Container<S>) -> FileBytes {
    FileBytes::mapped(file.source().len())
}

/// The graph file at `path` opened in the budget `asked`, for an export to a table in `format`,
/// with its events or of its `topology`; with the accountant, whose limit is what the whole
/// export may hold there.
fn open(
    path: &Path,
    asked: &Budgeted,
    (topology, format): (bool, Format),
) -> Result<(Graph<MmapSource>, Arc<Budget>), Failure> {
    let opens = Opens {
        identifiers: true,
        events: !topology,
        ..Opens::default()
    };
    graph::open(path, asked, |file| {
        let ahead = Lists::about(file, topology, format).and_then(|lists| {
            let needs = lists.needs(opens.opening(file).kept(), file);
            Some(Box::new(lists.ids.ahead(asked.refused(&needs)?)))
        });
        Fixed {
            files: files(file),
            before: Some(Before::Opening(ahead)),
            ..opens.planned(file, "export", false)
        }
    })
}

/// The refusal of more than an export within `limits` counted.
fn past_plan(limits: Limits, e: &InsufficientBudget) -> Failure {
    failure::overrun("export", limits, e, false).on_existing_file()
}

/// Refuses, before the work, a graph with names that the file cannot give back. A table holds
/// text in UTF-8, and two names that are not could be written as one; a CSV file with a NUL
/// byte is read as no text. The names are read unless the `record` counts none that is not
/// UTF-8 and the `format` holds a NUL byte: a graph built before that count has none.
fn names_come_back<S: ByteSource + Sync>(
    nodes: &Nodes<'_, Section<'_, S>>,
    record: &Provenance,
    (path, format, limits): (&Path, Format, Limits),
) -> Result<(), Failure> {
    let dictionary = nodes.dictionary();
    // The names of the other kinds are written in digits and letters.
    let of_bytes = (dictionary.sets().iter())
        .map(Named::set)
        .filter(|set| matches!(set.kind(), KeyKind::Bytes | KeyKind::Fixed { .. }));
    let are_text = (record.parameters.get("counts.not_utf8")).is_some_and(|n| n == "0");
    let csv = matches!(format, Format::Csv);
    if are_text && !csv {
        return Ok(());
    }
    let (mut name, mut not_text, mut with_nul) = (Vec::new(), (0, None), (0, None));
    for (set, id) in of_bytes.flat_map(|set| (0..set.len()).map(move |id| (set, id))) {
        (set.normalized_key(NodeId::new(id), &mut name))
            .map_err(|e| graph::unread(path, limits, e))?;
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
/// The names `source` and `target` say that the edges have a direction, `source_type` and
/// `target_type` the type of each end, and an ingest drops the loops. How the identifiers are read,
/// the types of Parquet say, and of a text its first rows, so the reader is asked; an option that it
/// might not need is named when it does not answer in `memory`. Where the graph that an ingest
/// writes by itself has a file in its way, which may be `graph`, the command names a free one.
fn read_again<S: ByteSource + Sync>(
    graph: &Graph<S>,
    dictionary: &Dictionary<'_, Section<'_, S>>,
    record: &Provenance,
    (out, format, memory): (&Path, Format, &Memory),
) -> Option<String> {
    let loops = graph.stats(memory).ok().and_then(|s| s.lists);
    let keep = record
        .parameters
        .get("self_loops")
        .is_some_and(|l| l == "keep");
    let mut ids = dictionary.sets().iter().map(|of| match of.set().column() {
        IdColumnType::UInt { .. } => IdType::Integer,
        IdColumnType::Int { .. } => IdType::Signed,
        _ => IdType::String,
    });
    // The identifiers of every type are in the same two columns.
    let first = ids.next().unwrap_or(IdType::String);
    let ids = if ids.all(|of| of == first) {
        first
    } else {
        IdType::String
    };
    let understood = matches!(format, Format::Parquet)
        || FileSource::open(out).is_ok_and(|text| {
            TextReader::open_within(text, &TextOptions::default(), memory)
                .is_ok_and(|reader| reader.layout().all_ids() == ids)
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
/// A batch decodes the lists of as many nodes as it has rows, and the rows go to `writer`
/// that many at a time: the file is the same at any budget and thread count. `memory`, within
/// `limits`, holds what `sizes` says of a batch; the writer reserves its part itself.
/// `lines` hears of the rows as they are written.
fn edges<S: ByteSource>(
    (adjacency, events): (&Adjacency<'_>, Option<&AdjacencyEvents<'_>>),
    directed: bool,
    nodes: &Nodes<'_, S>,
    (sizes, memory, limits): (&Sizes, &Memory, Limits),
    (writer, failed): (&mut TableWriter, &dyn Fn(TableError) -> Failure),
    (path, lines): (&Path, &Lines),
) -> Result<u64, Failure> {
    let index = adjacency.index();
    let n = index.nodes();
    let unread = |e| graph::unread(path, limits, e);
    let (most, capacity) = (sizes.lists, sizes.rows);
    // Declared first, the reservation is released after what it covers is freed.
    let _held = memory
        .reserve("export batch", MemoryKind::Anonymous, sizes.held)
        .map_err(|e| past_plan(limits, &e))?;
    let mut batch = Batch::default();
    batch.reserve(sizes.entries, most);
    let (mut sources, mut targets) = (Vec::with_capacity(capacity), Vec::with_capacity(capacity));
    let mut rows = 0;
    let mut flush = |sources: &mut Vec<Option<u32>>, targets: &mut Vec<Option<u32>>| {
        let s = nodes.ids(sources.iter().copied()).map_err(unread)?;
        let t = nodes.ids(targets.iter().copied()).map_err(unread)?;
        let values: Vec<_> = s.values().chain(t.values()).collect();
        writer.write(&values).map_err(failed)?;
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
fn pairs_of<S: ByteSource + Sync>(graph: &Graph<S>, memory: &Memory) -> u64 {
    let entries = graph.index().entries();
    if graph.directed() {
        return entries;
    }
    let lists = graph.stats(memory).ok().and_then(|s| s.lists);
    (entries + lists.map_or(0, |l| l.loops)).div_ceil(2)
}

/// The lists that an export writes to a table in `format`: what the size of its batches
/// follows.
struct Lists {
    ids: IdForm,
    format: Format,
    /// The rows of the lists. Every edge of an undirected graph counts as one, though it writes
    /// about half of them: how many, its loops alone say, which only a decode finds.
    rows: u64,
    /// The entries of the largest list.
    largest: usize,
}

/// What a batch of an export has at the most, and what it holds.
struct Sizes {
    /// The lists that it decodes, and the entries of them.
    lists: usize,
    entries: usize,
    /// Its rows: no more than the lists have edges.
    rows: usize,
    /// The bytes of its rows, as nodes and as identifiers, and of the lists that it decodes.
    held: u64,
    /// The bytes of the writer of all the batches.
    writer: u64,
}

impl Lists {
    /// About those of the graph of `file`, with their events or only the `topology`, before it is
    /// open; `None` where its statistics do not say.
    fn about<S: ByteSource>(file: &Container<S>, topology: bool, format: Format) -> Option<Self> {
        let recorded = Recorded::of(file).ok()?;
        let [out, _] = stated(file).ok()?;
        let (out, ids) = (out?, IdForm::about(file)?);
        let sides = if recorded.directed { 1 } else { 2 };
        let entries = out.degrees().entries();
        Some(Self {
            ids,
            format,
            rows: if topology {
                entries
            } else {
                entries.max(sides * recorded.edges)
            },
            largest: out.degrees().max_degree() as usize,
        })
    }

    fn of(
        adjacency: &Adjacency<'_>,
        events: Option<&AdjacencyEvents<'_>>,
        ids: IdForm,
        format: Format,
    ) -> Self {
        let index = adjacency.index();
        let largest = index.degrees(0..index.nodes()).max();
        Self {
            ids,
            format,
            rows: events.map_or(index.entries(), AdjacencyEvents::events),
            largest: largest.map_or(0, |d| d as usize),
        }
    }

    /// The batches in a budget with `room` bytes left: of [`BATCH_ENTRIES`] pairs, halved while
    /// their rows and what the writer holds for one batch of them take more than
    /// [`BATCH_BYTES`]; at least one. For Arrow and Parquet, whose files the batch shapes, they
    /// depend on the identifiers' type and the longest of them alone. A CSV or JSON file is the
    /// same at any batch, so there it is also halved, down to [`LEAST_ENTRIES`], while it does
    /// not fit in `room`.
    fn batch(&self, room: u64) -> Sizes {
        let longest = self.ids.longest;
        let all = usize::try_from(self.rows).unwrap_or(usize::MAX);
        let row = 2 * widen(size_of::<Option<u32>>()) + 2 * self.ids.ids_bytes(1);
        let columns: Vec<Type> = ends(&self.ids).into_iter().map(|(_, ty)| ty).collect();
        let sizes = |lists: usize| {
            let entries = Batch::entries_for(lists.max(self.largest));
            let rows = lists.min(all);
            Sizes {
                lists,
                entries,
                rows,
                held: widen(rows) * row + Batch::bytes_for(widen(entries), lists),
                writer: self.format.bound(&columns, self.rows, lists, longest),
            }
        };
        let file = Format::Csv.bound(&[], 0, 0, 0);
        let one = |lists: usize| {
            let writer = self.format.bound(&columns, widen(lists), lists, longest);
            widen(lists) * row + writer - file
        };
        let mut lists = BATCH_ENTRIES;
        while lists > 1 && one(lists) > BATCH_BYTES {
            lists /= 2;
        }
        if matches!(self.format, Format::Csv | Format::Json) {
            while lists > LEAST_ENTRIES && sizes(lists).held + file > room {
                lists /= 2;
            }
        }
        sizes(lists)
    }

    /// The bytes that the file of their `rows` takes, written in batches of so many: the least,
    /// where a row has some for each identifier, and about the most. Parquet writes an identifier
    /// that repeats in next to nothing.
    fn file_bytes(&self, rows: u64, batch: usize) -> (u64, u64) {
        let of = |characters| {
            let ends = ends(&self.ids);
            let columns: Vec<_> = (ends.iter())
                .map(|(name, ty)| (name.as_str(), *ty, characters))
                .collect();
            self.format.file_bytes(&columns, rows, widen(batch))
        };
        let least = if self.format == Format::Parquet {
            0
        } else {
            of(1)
        };
        (least, of(self.ids.average))
    }

    /// The least that an export of them holds, on the open graph of `file` that takes `graph`
    /// bytes.
    fn needs<S: ByteSource>(&self, graph: u64, file: &Container<S>) -> Fixed {
        let least = self.batch(0);
        Fixed {
            operation: "export",
            holds: vec![
                ("graph indexes", graph),
                ("export batch", least.held),
                ("output's writer", least.writer),
            ],
            files: files(file),
            before: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::path::Path;
    use std::sync::Arc;

    use everygraph_core::{ByteSource, Memory, budget_for, untracked, widen};
    use everygraph_engine::planner::{self, Origin};
    use everygraph_format::adjacency::{Adjacency, Batch};
    use everygraph_io::table::{Format, TableError};
    use serde_json::Value;

    use crate::args::{self, Command};
    use crate::graph::tests::opened;
    use crate::machine::Budgeted;
    use crate::progress::tests::{PIPED, done};
    use crate::progress::{Lines, Phase};
    use crate::table::tests::{RESOLUTION, Scratch, cycle, ingested, long};
    use everygraph_host::table::{self, Nodes};

    /// What the export of `graph` to `out` in a budget of `budget` bytes is asked.
    fn asked(graph: &Path, out: &Path, budget: u64) -> super::Args {
        let line: Vec<OsString> = [graph.as_os_str(), "--out".as_ref(), out.as_os_str()]
            .into_iter()
            .map(OsString::from)
            .chain(["--overwrite", "--memory"].map(Into::into))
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
    fn export(graph: &Path, out: &Path, budget: u64) -> Result<u8, Value> {
        let export = asked(graph, out, budget);
        let measure = untracked::Measure::start();
        let status = super::run(&export.graph, &export.common, export.topology_only);
        let beyond = measure.peak().unwrap();
        assert!(
            beyond <= RESOLUTION,
            "{out:?}: {beyond} bytes beyond the ledger"
        );
        status.map_err(|failure| failure.document())
    }

    /// The export of `graph` to a file `name` runs at the smallest budget that
    /// its refusal names, which is refused with the same figure one byte below; and writes the
    /// same bytes there as in a budget of 1 GB. Returns the refusal.
    fn the_same_at_its_smallest_budget(dir: &Path, graph: &Path, name: &str) -> Value {
        let whole = dir.join(format!("whole-{name}"));
        assert_eq!(export(graph, &whole, 1 << 30), Ok(0), "{name}");
        let out = dir.join(name);
        // The graph is opened first, and the rest is counted then.
        let opened = export(graph, &out, 1).unwrap_err()["needs_bytes"].as_u64();
        let refused = export(graph, &out, opened.unwrap()).unwrap_err();
        let smallest = refused["smallest_budget_bytes"].as_u64().unwrap();
        let below = export(graph, &out, smallest - 1).unwrap_err();
        assert_eq!(below["smallest_budget_bytes"], smallest, "{name}: {below}");
        assert_eq!(export(graph, &out, smallest), Ok(0), "{name}");
        assert!(
            std::fs::read(&out).unwrap() == std::fs::read(&whole).unwrap(),
            "{name}: another file"
        );
        refused
    }

    /// What `refusal` counts for the batch of the export.
    fn batch_of(refusal: &Value) -> Option<u64> {
        let holders = refusal["cause"]["parts"]["holders"].as_array().unwrap();
        let batch = holders.iter().find(|h| h["name"] == "export batch");
        batch.and_then(|batch| batch["bytes"].as_u64())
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
            let graph = opened(&path);
            let nodes = Nodes::new(graph.dictionary(&memory).unwrap());
            let data = graph.data().unwrap();
            let bytes = everygraph_core::ByteSource::as_slice(&data).unwrap();
            let adjacency = Adjacency::new(graph.index(), bytes).unwrap();
            let total = super::pairs_of(&graph, &memory);
            assert_eq!(total, graph.edges());
            let lines = Lines::new(PIPED, false);
            lines.start(Phase::told("writing", "rows", Some(total)));
            let failed = |e: TableError| -> crate::failure::Failure { panic!("{e:?}") };
            let ids = nodes.form().unwrap();
            let batch = super::Lists::of(&adjacency, None, ids, Format::Csv).batch(u64::MAX);
            let mut rows = 0;
            table::write(
                (&dir.join("g.csv"), Format::Csv, &[]),
                (&memory, &failed),
                &super::ends(&ids),
                |writer| {
                    rows = super::edges(
                        (&adjacency, None),
                        directed,
                        &nodes,
                        (&batch, &memory, (u64::MAX, None)),
                        (writer, &failed),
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
        let graph_file = opened(graph);
        let nodes = Nodes::new(graph_file.dictionary(&memory).unwrap());
        let mut record = graph_file.container().graph_record().unwrap();
        for key in without {
            assert!(record.parameters.remove(*key).is_some(), "{key}");
        }
        (record.parameters).insert("ids".to_owned(), "integer".to_owned());
        let named = super::names_come_back(&nodes, &record, (graph, Format::Csv, (0, None)));
        let ids = nodes.dictionary();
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
                let export = asked(&graph, &out, 1 << 30);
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

    /// What a batch reserves is what its buffers hold, for the lists that it decodes and for
    /// its rows, which are no more than those of the graph.
    #[test]
    fn a_batch_is_reserved_as_held() {
        let dir = Scratch::new("export-batch");
        let graph = opened(&cycle(&dir, "ring", (3_000, true), long));
        let memory = Memory::unlimited();
        let nodes = Nodes::new(graph.dictionary(&memory).unwrap());
        let ids = nodes.form().unwrap();
        for (rows, largest, format) in [
            (0, 0, Format::Csv),
            (3_000, 1, Format::Arrow),
            (300_000, 300_000, Format::Json),
            (1 << 30, 1 << 20, Format::Parquet),
        ] {
            let lists = super::Lists {
                ids,
                format,
                rows,
                largest,
            };
            for sizes in [0, u64::MAX].map(|room| lists.batch(room)) {
                let mut batch = Batch::default();
                batch.reserve(sizes.entries, sizes.lists);
                let row = 2 * widen(size_of::<Option<u32>>()) + 2 * ids.ids_bytes(1);
                let rows = widen(sizes.lists).min(rows);
                assert_eq!(widen(sizes.rows), rows);
                assert_eq!(sizes.held, widen(batch.heap_bytes()) + rows * row);
            }
        }
    }

    /// The batch of a CSV export fits beside the page tables of the whole graph file, whose lists
    /// it reads in the map: also in the budgets where a batch would just fit beside those of
    /// the rest of the file, which its opening alone reads.
    #[test]
    fn a_batch_fits_beside_the_page_tables_of_the_lists() {
        let dir = Scratch::new("export-room");
        let far = (0..500_000_u64).map(|i| format!("{} {}\n", i % 100_000, i * 7919 % 100_003));
        let path = ingested(&dir, "far", &far.collect::<String>(), true);
        let file = opened(&path);
        let whole = super::files(file.container());
        let opening = planner::opened_files(whole.mapped, file.data().unwrap().len(), false);
        let missing = budget_for(0, 1, whole) - budget_for(0, 1, opening);
        assert!(missing > 4_096, "{missing}");
        // What an export in `bytes` holds beside its batch, and the batch.
        let sized = |bytes: u64| {
            let asked = Budgeted {
                bytes,
                from: Origin::Argument,
                memory: None,
            };
            let (graph, budget) = super::open(&path, &asked, (false, Format::Csv)).unwrap();
            let memory = Memory::from(Arc::clone(&budget));
            let nodes = Nodes::new(graph.dictionary(&memory).unwrap());
            let data = graph.data().unwrap();
            let adjacency = Adjacency::new(graph.index(), data.as_slice().unwrap()).unwrap();
            let events = graph.events(&memory).unwrap().map(|(events, _)| events);
            let ids = nodes.form().unwrap();
            let lists = super::Lists::of(&adjacency, events.as_ref(), ids, Format::Csv);
            let batch = lists.batch(memory.available());
            (budget.used(), batch.held + batch.writer, batch.lists)
        };
        let (mut bytes, mut seen) = (1 << 30, 0);
        loop {
            let (used, batch, lists) = sized(bytes);
            assert!(budget_for(used + batch, 1, whole) <= bytes, "{lists}");
            if lists == super::LEAST_ENTRIES {
                break;
            }
            seen += 1;
            // The most that no longer holds this batch.
            bytes = budget_for(used + batch, 1, whole) - 1;
            assert!(bytes >= budget_for(used + batch, 1, opening));
        }
        assert!(seen > 3, "{seen}");
    }

    /// An export holds what it reserves, and its file does not depend on the budget. Pairs
    /// of identifiers of 4,000 bytes, on a directed graph, whose two columns differ, and an
    /// undirected one: a batch's rows and what the writer holds for it take at most 64 MiB
    /// in each format, and twice its rows more; a CSV or JSON export, whose file the batch
    /// does not shape, takes a smaller batch where the budget asks it to and runs where a
    /// Parquet export, whose batch follows from the graph alone, is refused. A star of
    /// 300,000 leaves has a list longer than a batch, written in every format in more than
    /// one batch, and so has a pair that the input repeats 200,000 times.
    #[test]
    fn an_export_holds_its_rows_in_its_budget() {
        let dir = Scratch::new("export");
        for directed in [true, false] {
            let name = if directed { "directed" } else { "undirected" };
            let graph = cycle(&dir, name, (2_000, directed), long);
            let largest = if directed { 1 } else { 2 };
            let smallest = ["csv", "json"].map(|f| {
                let refused = the_same_at_its_smallest_budget(&dir, &graph, &format!("{name}.{f}"));
                refused["smallest_budget_bytes"].as_u64().unwrap()
            });
            let parquet = dir.join(format!("{name}.parquet"));
            let refused = export(&graph, &parquet, smallest[0].max(smallest[1])).unwrap_err();
            assert_eq!(refused["step"], "export", "{name}: {refused}");
            let memory = Memory::unlimited();
            let file = opened(&graph);
            let nodes = Nodes::new(file.dictionary(&memory).unwrap());
            let ids = nodes.form().unwrap();
            let columns: Vec<_> = super::ends(&ids).into_iter().map(|(_, ty)| ty).collect();
            let longest = ids.longest;
            let row = 2 * widen(size_of::<Option<u32>>()) + 2 * ids.ids_bytes(1);
            for format in [Format::Csv, Format::Json, Format::Arrow, Format::Parquet] {
                let bytes = |rows: usize| {
                    let writer = format.bound(&columns, widen(rows), rows, longest);
                    widen(rows) * row + writer - Format::Csv.bound(&[], 0, 0, 0)
                };
                let lists = super::Lists {
                    ids,
                    format,
                    rows: 1 << 40,
                    largest,
                };
                let most = lists.batch(u64::MAX).lists;
                assert!(
                    most >= 1 << 10 && bytes(most) <= super::BATCH_BYTES,
                    "{format:?}: {most}"
                );
                assert!(bytes(2 * most) > super::BATCH_BYTES, "{format:?}: {most}");
                let tight = lists.batch(0).lists;
                let shaped = matches!(format, Format::Arrow | Format::Parquet);
                let least = if shaped { most } else { super::LEAST_ENTRIES };
                assert_eq!(tight, least, "{format:?}");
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
            let refused = the_same_at_its_smallest_budget(&dir, &star, name);
            // The largest list is held whole.
            assert!(batch_of(&refused) > Some(4 * leaves), "{name}: {refused}");
        }
    }
}
