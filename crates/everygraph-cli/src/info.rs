// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `everygraph info GRAPH` (`docs/api-sketch.md` § 3.2, "What it prints", and § 5.1):
//! what the file holds and what was computed so far, on standard output (S-1). With
//! `--json`, the info document (`urn:everygraph:schema:info:1`, § 5.3), which also
//! lists every section.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use everygraph_core::{ByteSource, Memory};
use everygraph_format::container::{BLOCK, FACTS, FORMAT, Form, Kind, ListedResult, Provenance};
use everygraph_host::Opens;
use everygraph_host::explain::shown_parameter;
use everygraph_host::reading::Reading;
use everygraph_host::render::Surface;
use everygraph_host::render::dropped;
use everygraph_host::text::{FORMAT_NOTE, command, format_of_file, phrases, wrap_clauses};
use everygraph_ingest::graph::Graph;
use everygraph_ingest::ids::{KeyKind, NodeType, NodeTypes};
use everygraph_io::MmapSource;
use everygraph_kernels::operation::Shape;
use everygraph_kernels::result::{Fact, FactSpec, RunFacts};
use serde_json::{Map, Value, json};

use crate::facts::fact_json;
use crate::failure::Failure;
use crate::graph::{self, Newest, UNSETTLED};
use crate::machine::Machine;
use crate::output;
use crate::render::{
    Style, WIDTH, age, count, counted, date, duration, printable, size, timestamp, wrap,
};

const HELP: &str = "\
What a graph file holds and what was computed so far.

Usage
  everygraph info GRAPH [--json]

Options
  --json                print it as JSON, with nothing around it
  -h, --help            this text
";

/// What the command was asked.
#[derive(Debug, clap::Args)]
#[command(override_help = HELP)]
pub(crate) struct Args {
    #[arg(value_name = "GRAPH")]
    graph: PathBuf,
    #[arg(long)]
    json: bool,
}

/// Runs the command; returns the exit status.
pub(crate) fn main(args: &Args) -> u8 {
    run(&args.graph, args.json).unwrap_or_else(|failure| failure.report(args.json))
}

fn run(path: &Path, json: bool) -> Result<u8, Failure> {
    let given = crate::args::environment()?;
    let asked = Machine::probe().budget(given.as_ref());
    let opened = asked.and_then(|asked| {
        let opened = graph::open(path, &asked, |file| {
            Opens::default().planned(file, "info", false)
        })?;
        Ok((opened, asked.limits()))
    });
    let ((graph, budget), limits) = opened.map_err(Failure::by_variable)?;
    let memory = Memory::from(budget);
    let record = graph
        .container()
        .graph_record()
        .map_err(|e| graph::container_error(path, &e))?;
    let results = graph
        .container()
        .results()
        .map_err(|e| graph::container_error(path, &e))?;
    let types = graph.node_types(&memory);
    let types = types.map_err(|e| graph::unread(path, limits, e))?;
    let info = Info {
        path,
        graph: &graph,
        record: &record,
        types,
        results: &results,
        newest: graph::newest(path, None)?,
        now: everygraph_io::now_ns(),
    };
    let printed = if json {
        output::document(&info.document())
    } else {
        output::print(&info.text(crate::render::stdout()))
    };
    printed.map_err(Failure::on_existing_file)?;
    Ok(0)
}

/// Why a stored result is not served any more, as its record alone says.
fn stale(result: &ListedResult) -> Option<&'static str> {
    match result.form {
        // A record that cannot be read does not say of which graph the result is.
        Form::Damaged => return Some("damaged"),
        Form::Columns | Form::Parts => {}
    }
    if !result.of_this_graph {
        return Some("graph");
    }
    if !result.changed.is_empty() {
        return Some("input");
    }
    let version = result.provenance.parameters.get("version");
    let parameters = result.provenance.parameters.iter();
    let current = everygraph_engine::operation(
        &result.provenance.operation,
        parameters.map(|(k, v)| (k.as_str(), v.as_str())),
    )
    .map(|e| e.version.to_string());
    (version != current.as_ref()).then_some("version")
}

/// The operation of `result`, which its name has too where its record is damaged.
fn operation(result: &ListedResult) -> &str {
    match result.form {
        Form::Damaged => result.name.split('/').nth(1).unwrap_or_default(),
        Form::Columns | Form::Parts => &result.provenance.operation,
    }
}

/// The facts of the run of `result`, as its record holds them: those its operation's
/// entry declares, by name and typed, and those the executor measured.
fn facts(result: &ListedResult) -> (Vec<(FactSpec, Fact)>, RunFacts) {
    let p = &result.provenance;
    let recorded: Vec<(&str, &str)> = p
        .parameters
        .iter()
        .filter_map(|(k, v)| Some((k.strip_prefix(FACTS)?, v.as_str())))
        .collect();
    let entry = everygraph_engine::operation(
        &p.operation,
        p.parameters.iter().map(|(k, v)| (k.as_str(), v.as_str())),
    );
    let mut specs: Vec<FactSpec> = Vec::new();
    for call in entry.map(|e| e.variants(0)).unwrap_or_default() {
        for f in call.result(Shape::default()).facts {
            if !specs.iter().any(|s| s.name == f.name) {
                specs.push(*f);
            }
        }
    }
    let declared = specs
        .into_iter()
        .filter_map(|s| {
            let (_, text) = recorded.iter().find(|(n, _)| *n == s.name)?;
            Some((s, Fact::parse(s.ty, text)?))
        })
        .collect();
    (declared, RunFacts::recorded(recorded))
}

/// The seconds a record's run took, when it says.
fn seconds(started: Option<i64>, finished: Option<i64>) -> Option<f64> {
    let ns = u64::try_from(finished?.checked_sub(started?)?).ok()?;
    Some(everygraph_core::seconds(ns))
}

struct Info<'a> {
    path: &'a Path,
    graph: &'a Graph<MmapSource>,
    /// The record of the build.
    record: &'a Provenance,
    /// The types of its nodes.
    types: NodeTypes<'a>,
    results: &'a [ListedResult],
    newest: Newest,
    now: Option<i64>,
}

impl Info<'_> {
    fn parameter(&self, key: &str) -> &str {
        self.record.parameters.get(key).map_or("", String::as_str)
    }

    /// The direction of the edges, and what the build did with its rows.
    fn edges_text(&self) -> (&'static str, Vec<&'static str>) {
        let direction = if self.graph.directed() {
            "directed"
        } else {
            "undirected"
        };
        let duplicates = match self.parameter("duplicates") {
            "events" => "duplicates kept as events",
            "collapse" => "duplicates collapsed",
            "sum" => "duplicates summed",
            _ => "",
        };
        let loops = match self.parameter("self_loops") {
            "drop" => "self-loops dropped",
            "keep" => "self-loops kept",
            _ => "",
        };
        // The ends of an edge are of two types, and no row is a loop.
        let loops = if self.named_types().next().is_some() {
            ""
        } else {
            loops
        };
        let mut rows = vec![duplicates, loops];
        rows.retain(|said| !said.is_empty());
        (direction, rows)
    }

    /// The types of node with their names; none for a graph without.
    fn named_types(&self) -> impl Iterator<Item = (&str, &NodeType)> {
        let types = self.types.iter();
        types.filter_map(|of| Some((of.name.as_deref()?, of)))
    }

    /// What the identifiers are, of each type of node where they differ.
    fn ids_text(&self) -> String {
        let Some(first) = self.types.first() else {
            return "unknown".into();
        };
        if self.types.iter().all(|of| of.form.kind == first.form.kind) {
            return kind_text(first.form.kind);
        }
        let each = self
            .named_types()
            .map(|(name, of)| format!("{name}: {}", kind_text(of.form.kind)));
        each.collect::<Vec<_>>().join("; ")
    }

    /// The edge column declared at ingest for `role` (`weight`, `time`), if any.
    fn edge_column(&self, role: &str) -> Option<&str> {
        Some(self.parameter(role)).filter(|name| !name.is_empty())
    }

    /// The declared edge columns with their roles: `value (weight), block_time (time)`.
    fn columns_text(&self) -> String {
        ["weight", "time"]
            .into_iter()
            .filter_map(|role| Some(format!("{} ({role})", printable(self.edge_column(role)?))))
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn input_name(&self) -> Option<String> {
        let input = self.record.inputs.first()?;
        Some(printable(&input.name))
    }

    fn text(&self, style: Style) -> String {
        let dot = style.dot();
        let file = self.graph.container();
        let name = self
            .path
            .file_name()
            .map_or_else(String::new, |n| printable(&n.to_string_lossy()));
        let mut t = format!("{}{dot}{}", style.bold(&name), size(file.source().len()));
        if let Some(created) = self.record.finished {
            let _ = write!(t, "{dot}created {} UTC", date(created));
            if let Some(input) = self.input_name() {
                let _ = write!(t, " from {input}");
            }
        }
        t.push_str("\n\n");
        let label = |name: &str| style.dim(&format!("{name:<10}"));
        let (nodes, edges) = (
            count(u64::from(self.graph.nodes())),
            count(self.graph.edges()),
        );
        let width = nodes.len().max(edges.len());
        let (direction, rows) = self.edges_text();
        let of_types = self
            .named_types()
            .map(|(name, of)| format!("{} {name}", count(of.nodes.into())));
        let of_types = of_types.collect::<Vec<_>>().join(", ");
        let of_types = match of_types.is_empty() {
            true => of_types,
            false => {
                let start = 12 + width + dot.chars().count();
                let types = wrap_clauses(&" ".repeat(start), 12, &of_types, WIDTH);
                format!("{dot}{}", &types[start..])
            }
        };
        let _ = writeln!(t, "  {}{nodes:>width$}{of_types}", label("nodes"));
        // The degrees count the pairs (`docs/spec/graph-semantics.md` § 3).
        let between = match self.parameter("counts.pairs").parse() {
            Ok(pairs) if pairs != self.graph.edges() => {
                format!(" between {}", counted(pairs, "pair", "pairs"))
            }
            _ => String::new(),
        };
        let reading = Reading::recorded(&self.record.parameters);
        let (header, of_edges) = reading
            .map(|reading| reading.of_a_graph(Surface::Command, WIDTH - 12))
            .unzip();
        let (direction, other) = of_edges.unwrap_or_else(|| (direction.to_owned(), None));
        let edges = format!("{edges:>width$}{between}{dot}{direction}");
        let rows = rows.join(dot);
        let one_line = 12 + edges.chars().count() + dot.chars().count() + rows.chars().count();
        // A second line, under the first value, when one does not fit.
        let and = match (rows.is_empty(), one_line <= WIDTH) {
            (true, _) => String::new(),
            (_, true) => format!("{dot}{rows}"),
            (_, false) => format!("\n{}{rows}", " ".repeat(12)),
        };
        let under = |other: Option<String>| {
            other.map_or_else(String::new, |other| format!("\n{}{other}", " ".repeat(12)))
        };
        let _ = writeln!(t, "  {}{edges}{and}{}", label("edges"), under(other));
        if let Some((line, other)) = header.flatten() {
            let _ = writeln!(t, "  {}{line}{}", label("header"), under(other));
        }
        let _ = writeln!(t, "  {}{}", label("ids"), self.ids_text());
        let columns = self.columns_text();
        if !columns.is_empty() {
            let _ = writeln!(t, "  {}{columns}", label("columns"));
        }
        let recorded = |key: &str| self.parameter(key).parse().unwrap_or(0);
        let [rejected, loops, duplicates] =
            ["rejected", "self_loops", "duplicates"].map(|k| recorded(&format!("dropped.{k}")));
        let dropped = dropped(rejected, loops, duplicates);
        if !dropped.is_empty() {
            let _ = writeln!(t, "  {}{}", label("dropped"), dropped.join(dot));
        }
        let comments: u64 = recorded("counts.comments");
        if comments > 0 {
            let lines = counted(comments, "line", "lines");
            let _ = writeln!(t, "  {}{lines} at the head", label("comments"));
        }
        let reclaimable = file.reclaimable_bytes();
        let _ = write!(
            t,
            "  {}generation {}{dot}{} sections",
            label("file"),
            count(file.generation()),
            count(file.entries().len() as u64)
        );
        match &self.newest {
            // To make the file smaller would remove what is left of the commit.
            Newest::Lost(lost) => {
                let what = format!("it {}: {}", graph::has_lost(lost.generation), lost.notes[0]);
                let line = wrap(&format!("  {}", label("lost")), 12, &what, WIDTH);
                let _ = write!(t, "\n{line}");
            }
            Newest::Unsettled => {
                let line = wrap(&format!("  {}", label("unchecked")), 12, UNSETTLED, WIDTH);
                let _ = write!(t, "\n{line}");
            }
            Newest::Whole if reclaimable > 0 => {
                let _ = write!(t, "{dot}{} reclaimable", size(reclaimable));
            }
            Newest::Whole => {}
        }
        let _ = write!(t, "\n  {}{}", label("format"), format_of_file());
        let block = size(BLOCK);
        let _ = write!(
            t,
            "\n  {}each block of {block}, when a run first reads it",
            label("checked")
        );
        t.push_str("\n\n  computed so far");
        t.push_str(if self.results.is_empty() {
            "\n    nothing yet\n"
        } else {
            ", dates in UTC\n"
        });
        let labels: Vec<String> = self.results.iter().map(|r| self.label(r)).collect();
        let width = labels.iter().map(|l| l.chars().count()).max().unwrap_or(0) + 2;
        for (r, label) in self.results.iter().zip(&labels) {
            let p = &r.provenance;
            let mut facts = vec![size(r.bytes)];
            // The first fact the entry phrases: a line holds 80 columns (W-4).
            let declared = self::facts(r).0;
            let tol = p.parameters.get("tol").and_then(|tol| tol.parse().ok());
            let said = phrases(declared.iter().map(|(spec, fact)| (spec, *fact)), tol);
            facts.extend(said.into_iter().next());
            facts.extend(seconds(p.started, p.finished).map(duration));
            if let Some(finished) = p.finished {
                facts.push(date(finished));
                if let Some(now) = self.now {
                    let ago = u64::try_from(now.saturating_sub(finished) / 1_000_000_000);
                    facts.extend(ago.ok().map(age));
                }
            }
            match stale(r) {
                Some("damaged") => facts.push("damaged: everygraph verify says more".into()),
                Some("graph") => facts.push("stale: of an earlier graph".into()),
                Some("input") => {
                    facts.push(format!("stale: {} changed since", r.changed.join(", ")));
                }
                Some(_) => facts.push("stale: of another version".into()),
                None => {}
            }
            let _ = writeln!(t, "    {label:<width$}{}", facts.join(dot));
        }
        let next = match &self.newest {
            Newest::Lost(_) => Some("verify"),
            Newest::Unsettled => None,
            // A copy of the whole file is worth it from a fifth of it.
            Newest::Whole => (reclaimable > 0
                && reclaimable.saturating_mul(5) >= file.source().len())
            .then_some("compact"),
        };
        if let Some(next) = next {
            let next = command(next, &self.path.display().to_string(), &[]);
            let _ = write!(t, "\n  next: {}\n", style.bold(&next));
        }
        t
    }

    /// The operation of `r`, whose bare name is the call that gives no parameter on this
    /// graph, with the parameters that differ from that call's, as the headline of a plan
    /// shows them: `pagerank`, `pagerank (damping 0.5)`, `pagerank (weight pairs)`.
    fn label(&self, r: &ListedResult) -> String {
        let p = &r.provenance;
        let mut asked: BTreeMap<&str, String> = p
            .parameters
            .iter()
            .map(|(k, v)| (k.as_str(), v.clone()))
            // What a column is for follows from the parameters.
            .filter(|(k, _)| *k != "graph" && !k.starts_with(FACTS) && !k.starts_with("schema."))
            .collect();
        let recorded = asked.iter().map(|(k, v)| (*k, v.as_str()));
        let entry = everygraph_engine::operation(&p.operation, recorded);
        // The key of that call; an operation that this version does not have shows all of
        // its own.
        let mut bare: BTreeMap<&str, String> = BTreeMap::new();
        if let Some(entry) = entry {
            bare.insert("version", entry.version.to_string());
            bare.insert("deterministic", entry.sheet.deterministic.to_string());
        }
        for param in entry.iter().flat_map(|e| e.params) {
            let default = if param.column {
                Some(param.weight_of(self.edge_column("weight")))
            } else {
                param.default.map(Into::into)
            };
            if let Some(text) = default.and_then(|v| param.text(&v)) {
                bare.insert(param.name, text);
            }
        }
        asked.retain(|name, text| bare.get(name) != Some(text));
        let asked: Vec<String> = asked
            .into_iter()
            .map(|(name, text)| shown_parameter(name, &text.into()))
            .collect();
        let operation = printable(operation(r));
        if asked.is_empty() {
            operation
        } else {
            format!("{operation} ({})", asked.join(", "))
        }
    }

    fn document(&self) -> Value {
        let file = self.graph.container();
        let record = self.record;
        let counts = |prefix: &str| -> Map<String, Value> {
            record
                .parameters
                .iter()
                .filter_map(|(k, v)| {
                    Some((
                        k.strip_prefix(prefix)?.to_owned(),
                        v.parse::<u64>().ok()?.into(),
                    ))
                })
                .collect()
        };
        let sections: Vec<Value> = file
            .entries()
            .iter()
            .map(|e| json!({"name": &*e.name, "kind": kind_name(e.kind), "bytes": e.len}))
            .collect();
        let results: Vec<Value> = self
            .results
            .iter()
            .map(|r| {
                let p = &r.provenance;
                let (declared, run) = facts(r);
                let declared: Map<String, Value> = declared
                    .iter()
                    .map(|(s, v)| (s.name.to_owned(), fact_json(*v)))
                    .collect();
                let key: Map<String, Value> = p
                    .parameters
                    .iter()
                    .filter(|(k, _)| !k.starts_with(FACTS))
                    .map(|(k, v)| (k.clone(), v.clone().into()))
                    .collect();
                json!({
                    "operation": operation(r),
                    "section": r.name,
                    "bytes": r.bytes,
                    "engine": p.engine,
                    "finished": p.finished.map(timestamp),
                    "seconds": seconds(p.started, p.finished),
                    "parameters": key,
                    "facts": declared,
                    "run": everygraph_engine::run::run_json(&run),
                    "stale": stale(r),
                })
            })
            .collect();
        let lost = match &self.newest {
            Newest::Lost(lost) => Some(lost),
            Newest::Whole | Newest::Unsettled => None,
        };
        let notes: Vec<Value> = (lost.iter().flat_map(|lost| &lost.notes))
            .map(|note| json!({"section": null, "problem": note}))
            .collect();
        let inputs: Vec<Value> = record
            .inputs
            .iter()
            .map(|i| json!({"name": i.name, "bytes": i.bytes}))
            .collect();
        let mut document = json!({
            "schema": 1,
            "info": self.path.display().to_string(),
            "bytes": file.source().len(),
            "generation": file.generation(),
            "lost_generation": lost.and_then(|lost| lost.generation),
            "notes": notes,
            "format": {"number": FORMAT.to_string(), "note": FORMAT_NOTE},
            "graph": {
                "nodes": self.graph.nodes(),
                "edges": self.graph.edges(),
                "directed": self.graph.directed(),
                "self_loops": Some(self.parameter("self_loops")).filter(|p| !p.is_empty()),
                "duplicates": Some(self.parameter("duplicates")).filter(|p| !p.is_empty()),
                "ids": self.ids_text(),
                "weight": self.edge_column("weight"),
                "time": self.edge_column("time"),
            },
            "build": {
                "engine": record.engine,
                "finished": record.finished.map(timestamp),
                "seconds": seconds(record.started, record.finished),
                "inputs": inputs,
                "read": Reading::recorded(&record.parameters).map(|reading| reading.document()),
                "counts": counts("counts."),
                "dropped": counts("dropped."),
            },
            "reclaimable_bytes": file.reclaimable_bytes(),
            "block_bytes": BLOCK,
            "sections": sections,
            "results": results,
        });
        let types = self.named_types().map(
            |(name, of)| json!({"name": name, "nodes": of.nodes, "ids": kind_text(of.form.kind)}),
        );
        let types: Vec<Value> = types.collect();
        if !types.is_empty() {
            document["graph"]["node_types"] = types.into();
        }
        document
    }
}

/// What the identifiers of `kind` are, in words.
fn kind_text(kind: KeyKind) -> String {
    match kind {
        KeyKind::Integers => "integers".into(),
        KeyKind::Hex { digits, .. } => format!("hexadecimal ({digits} digits)"),
        KeyKind::Uuid => "UUIDs".into(),
        KeyKind::Base58 { .. } => "base58".into(),
        KeyKind::Fixed { width } => format!("binary ({width} bytes)"),
        _ => "text".into(),
    }
}

/// The kind of a section, in words (`docs/spec/eg-container.md` § 5).
fn kind_name(kind: Kind) -> String {
    let name = match kind {
        Kind::PROVENANCE => "provenance",
        Kind::ADJACENCY_INDEX => "adjacency index",
        Kind::ADJACENCY_DATA => "adjacency data",
        Kind::ID_DICTIONARY => "identifier dictionary",
        Kind::ADJACENCY_EVENTS => "adjacency events",
        Kind::SEGMENTS => "segments",
        Kind::COLUMN => "column",
        Kind::COLUMN_LAYOUT => "column layout",
        Kind::COLUMN_STATS => "column statistics",
        Kind::RESULT => "result",
        Kind::ADJACENCY_STATS => "adjacency statistics",
        other => return format!("kind {}", other.code()),
    };
    name.to_owned()
}

#[cfg(test)]
mod tests {
    use everygraph_format::container::{Form, ListedResult, Provenance};

    use super::stale;

    #[test]
    fn a_result_is_damaged_or_stale_for_its_graph_then_its_inputs_then_its_version() {
        let mut r = ListedResult {
            name: "results/pagerank/0".into(),
            form: Form::Damaged,
            bytes: 1,
            provenance: Provenance {
                operation: "unknown".into(),
                ..Provenance::default()
            },
            of_this_graph: false,
            changed: vec!["nodes/arrow/age".into()],
        };
        assert_eq!(stale(&r), Some("damaged"));
        r.form = Form::Columns;
        assert_eq!(stale(&r), Some("graph"));
        r.of_this_graph = true;
        assert_eq!(stale(&r), Some("input"));
        r.changed.clear();
        assert_eq!(stale(&r), None);
    }
}
