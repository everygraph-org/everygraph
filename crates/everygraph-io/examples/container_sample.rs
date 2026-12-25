// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The Rust side of `tools/check_container_python.py`, which compares it with the
//! independent Python reader (`tools/eg_container.py`):
//!
//! - `write PATH` writes a sample `.eg` container to `PATH` (as `PATH.partial`, then
//!   [`persist`]ed) and prints what it holds;
//! - `list PATH` prints what the container at `PATH` holds, as the Rust reader opens it
//!   (the check script uses it on files it has patched), or `{"error": "…"}`.
//!
//! The listing is JSON on standard output: generation, version, whether the reader
//! fell back to an older commit, the graph identity and the column digests the graph's
//! record gives, the counts of each adjacency's `.stats` section, every section, and
//! every result with its form, its descriptor and the facts of its run.
//!
//! The sample has two commits: a small graph (the two sections of a compressed
//! adjacency and its statistics, the column that counts the rows of each pair and one of
//! the nodes, each with its layout and statistics, a provenance record that holds their
//! digests, an empty section, one of a kind no specification defines, and sections of 0
//! to 70,000 bytes, so that BLAKE3's tree has one and several chunks), then a result
//! appended in its stored form (a column with its record, which holds the facts of its
//! run) and one section removed — so it also holds a replaced table of contents and bytes
//! no commit refers to.
//!
//! ```sh
//! cargo run -p everygraph-io --example container_sample -- write sample.eg
//! cargo run -p everygraph-io --example container_sample -- list sample.eg
//! ```

#![forbid(unsafe_code)]
#![allow(
    clippy::disallowed_methods,
    reason = "a sample program sizes its buffers directly"
)]

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;

use everygraph_core::{ByteSource, Memory};
use everygraph_format::adjacency::{
    self, AdjacencyIndex, AdjacencyStats, DegreeProfile, InListsCounter, ListCounts,
};
use everygraph_format::columns::{ColumnSpec, ColumnType, write_column};
use everygraph_format::container::{
    Container, Domain, FACTS, Form, Input, Kind, Provenance, ResultKey, Role, Writer,
};
use everygraph_format::identity;
use everygraph_io::{FileSink, FileSource, persist};
use everygraph_oracle::rng::SplitMix64;

fn record(operation: &str) -> Provenance {
    Provenance {
        engine: format!("everygraph {}", env!("CARGO_PKG_VERSION")),
        operation: operation.into(),
        started: Some(1_764_100_000_000_000_000),
        finished: Some(1_764_100_001_500_000_000),
        inputs: vec![Input {
            name: "edges.csv".into(),
            bytes: 1234,
            modified: Some(1_764_000_000_000_000_000),
            algorithm: "blake3".into(),
            digest: vec![0xAB; 32],
        }],
        parameters: [("directed", "true"), ("seed", "42")]
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect(),
    }
}

/// Writes the sample container to `path`.
fn write(path: &Path) -> Result<(), Box<dyn std::error::Error>> {
    // A ring of 1,000 nodes with chords, as a compressed adjacency.
    let n = 1000u32;
    let mut offsets = vec![0u64];
    let mut targets = Vec::new();
    let mut counts = ListCounts::default();
    let mut in_lists = InListsCounter::new(&Memory::unlimited(), n)?;
    for v in 0..n {
        let mut list = vec![(v + 1) % n, (v + n - 1) % n, (v * 7 + 3) % n];
        list.sort_unstable();
        list.dedup();
        list.retain(|&t| t != v);
        counts.add_list(v, list.iter().copied());
        for &t in &list {
            in_lists.add(v, t);
        }
        targets.extend_from_slice(&list);
        offsets.push(targets.len() as u64);
    }
    let encoded = adjacency::encode(&offsets, &targets)?;
    let index = AdjacencyIndex::parse(&encoded.index)?;
    let stats =
        AdjacencyStats::new(DegreeProfile::of(&index), counts).with_in_lists(in_lists.finish());
    let private = Kind::new(0x8000_0001).ok_or("kind")?;

    let partial = path.with_extension("eg.partial");
    let mut w = Writer::create(FileSink::create(&partial)?)?;
    w.add_section(
        "adjacency.out.index",
        Kind::ADJACENCY_INDEX,
        &encoded.index,
        None,
    )?;
    w.add_section(
        "adjacency.out.data",
        Kind::ADJACENCY_DATA,
        &encoded.data,
        None,
    )?;
    let hash = |name| w.get(name).map_or([0; 32], |e| e.hash);
    let binding =
        AdjacencyStats::binding(&hash("adjacency.out.index"), &hash("adjacency.out.data"));
    let stats = stats.to_bytes(&binding);
    w.add_section("adjacency.out.stats", Kind::ADJACENCY_STATS, &stats, None)?;
    w.add_section(
        "ids.header",
        Kind::ID_DICTIONARY,
        &SplitMix64::new(1).bytes(64),
        None,
    )?;
    // A property column, with its layout and statistics: its digest is in the record.
    let degrees: Vec<u64> = (0..n).map(|v| u64::from(v % 3 + 2)).collect();
    let spec = ColumnSpec::new("degree", ColumnType::UInt64, u64::from(n));
    write_column(&mut w, "nodes", &spec, &degrees[..], None)?;
    // The rows of each pair: the graph sums its duplicates, so its identity covers them.
    let rows: Vec<u64> = (0..targets.len() as u64).map(|e| e % 4 + 1).collect();
    let spec = ColumnSpec::new("edges", ColumnType::UInt64, targets.len() as u64);
    write_column(&mut w, "adjacency.out.pair", &spec, &rows[..], None)?;
    let mut ingest = record("ingest");
    ingest.parameters.insert("duplicates".into(), "sum".into());
    let memory = Memory::unlimited();
    identity::seal(&mut w, "provenance/ingest", ingest, true, &memory)?;
    w.add_section("empty", private, &[], None)?;
    w.add_section(
        "x.chunk-boundary",
        private,
        &SplitMix64::new(2).bytes(1024),
        None,
    )?;
    w.add_section(
        "x.many-chunks",
        private,
        &SplitMix64::new(3).bytes(70_000),
        None,
    )?;
    w.add_section(
        "x.unknown-kind",
        Kind::new(0xC0DE).ok_or("kind")?,
        &SplitMix64::new(4).bytes(17),
        None,
    )?;
    w.commit()?;
    let key = ResultKey::new(w.graph_identity()?, "pagerank", 1, true)?
        .with("damping", "0.85")?
        .describe(Domain::Nodes, [("pagerank", Role::Value)])?;
    let ranks: Vec<f64> = (0..n).map(|v| f64::from(v + 1) / 500_500.0).collect();
    let facts = [
        ("iterations", "38"),
        ("converged", "true"),
        ("memory.peak", "9000"),
    ];
    let about = Provenance {
        operation: String::new(),
        parameters: facts
            .iter()
            .map(|(k, v)| (format!("{FACTS}{k}"), (*v).to_owned()))
            .collect::<BTreeMap<_, _>>(),
        ..record("pagerank")
    };
    w.begin_result(&key, &about)?;
    let spec = ColumnSpec::new("pagerank", ColumnType::Float64, u64::from(n));
    let mut column = w.result_column(&key, &spec)?;
    column.write_batch(&[ranks[..].into()], &[])?;
    column.finish()?;
    w.remove("x.chunk-boundary")?;
    w.commit()?;
    drop(w);
    persist(&partial, path)?;
    Ok(())
}

/// What the container at `path` holds, as JSON.
fn list(path: &Path) -> String {
    let file = match FileSource::open(path)
        .map_err(|e| e.to_string())
        .and_then(|source| Container::open(source).map_err(|e| e.to_string()))
    {
        Ok(file) => file,
        // Debug quoting is valid JSON for the ASCII messages of the reader.
        Err(e) => return format!("{{\"error\": {e:?}}}\n"),
    };
    let identity = match file.graph_identity() {
        Ok(id) => format!("\"{id}\""),
        Err(_) => "null".to_owned(),
    };
    let mut digests = Vec::new();
    for e in file.entries() {
        if let Ok(Some(d)) = file.column_digest(&e.name) {
            digests.push(format!("\"{}\": \"{d}\"", e.name));
        }
    }
    let mut stats = Vec::new();
    for e in file.entries() {
        if let (Kind::ADJACENCY_STATS, Some(base)) = (e.kind, e.name.strip_suffix(".stats")) {
            stats.push(format!("\"{base}\": {}", stats_json(&file, base)));
        }
    }
    let mut out = format!(
        "{{\"generation\": {}, \"version\": [{}, {}], \"recovered\": {}, \"identity\": {identity}, \"columns\": {{{}}}, \"stats\": {{{}}}, \"results\": {}, \"sections\": [",
        file.generation(),
        file.version().0,
        file.version().1,
        file.recovered_from().is_some(),
        digests.join(", "),
        stats.join(", "),
        results_json(&file),
    );
    for (i, e) in file.entries().iter().enumerate() {
        let hash: String = e.hash.iter().map(|b| format!("{b:02x}")).collect();
        let provenance = e
            .provenance
            .as_ref()
            .map_or("null".to_owned(), |p| format!("\"{p}\""));
        out.push_str(&format!(
            "{}{{\"name\": \"{}\", \"kind\": {}, \"codec\": {}, \"offset\": {}, \"length\": {}, \"hash\": \"{hash}\", \"provenance\": {provenance}}}",
            if i == 0 { "" } else { ", " },
            e.name,
            e.kind.code(),
            e.codec.code(),
            e.offset,
            e.len,
        ));
    }
    out.push_str("]}\n");
    out
}

/// Every result of `file`, as JSON: its name, form, domain, the role of each column and
/// the facts of its run; `null` when the results cannot be listed.
fn results_json(file: &Container<FileSource>) -> String {
    let Ok(listed) = file.results() else {
        return "null".to_owned();
    };
    let items: Vec<String> = listed
        .iter()
        .map(|r| {
            let form = match r.form {
                Form::Columns => "columns",
                Form::Parts => "parts",
                Form::Values => "values",
                Form::Unknown => "unknown",
                Form::Damaged => "damaged",
            };
            let p = &r.provenance.parameters;
            let domain = p
                .get("schema.domain")
                .map_or("null".to_owned(), |d| format!("\"{d}\""));
            let columns: Vec<String> = p
                .iter()
                .filter_map(|(k, v)| Some(format!("\"{}\": \"{v}\"", k.strip_prefix("schema.column.")?)))
                .collect();
            let facts: Vec<String> = r
                .provenance
                .parameters
                .iter()
                .filter_map(|(k, v)| Some(format!("\"{}\": \"{v}\"", k.strip_prefix(FACTS)?)))
                .collect();
            format!(
                "{{\"name\": \"{}\", \"form\": \"{form}\", \"domain\": {domain}, \"columns\": {{{}}}, \"facts\": {{{}}}}}",
                r.name,
                columns.join(", "),
                facts.join(", ")
            )
        })
        .collect();
    format!("[{}]", items.join(", "))
}

/// The counts of the `.stats` section of adjacency `base`, as JSON; `null` unless the
/// section and its index match their hashes, the record is bound to the index and the
/// data, and the counts keep the rules.
fn stats_json(file: &Container<FileSource>, base: &str) -> String {
    let read = |name: String| -> Option<Vec<u8>> {
        file.verify(&name).ok()?;
        let section = file.section(&name).ok()?;
        let mut bytes = vec![0; usize::try_from(section.len()).ok()?];
        section.read_at(0, &mut bytes).ok()?;
        Some(bytes)
    };
    let parsed = read(format!("{base}.index"))
        .and_then(|bytes| AdjacencyIndex::parse(&bytes).ok())
        .zip(read(format!("{base}.stats")))
        .and_then(|(index, bytes)| {
            let hash = |name: String| file.get(&name).map_or([0; 32], |e| e.hash);
            let binding = AdjacencyStats::binding(
                &hash(format!("{base}.index")),
                &hash(format!("{base}.data")),
            );
            AdjacencyStats::parse(&bytes, &index, &binding)
                .ok()
                .flatten()
        });
    let Some(stats) = parsed else {
        return "null".to_owned();
    };
    let (d, l) = (stats.degrees(), stats.lists());
    let in_lists = stats.in_lists();
    let or_null = |x: Option<u64>| x.map_or_else(|| "null".to_owned(), |x| x.to_string());
    let list = |xs: &[u64]| {
        let xs: Vec<String> = xs.iter().map(u64::to_string).collect();
        format!("[{}]", xs.join(", "))
    };
    format!(
        "{{\"nodes\": {}, \"entries\": {}, \"max_degree\": {}, \"loops\": {}, \"gap_bits\": {}, \"hubs\": {}, \"hub_lines\": {}, \"range_nodes\": {}, \"lists\": {}, \"bucket_entries\": {}, \"range_entries\": {}, \"in_max_degree\": {}, \"in_data_bytes\": {}}}",
        d.nodes(),
        d.entries(),
        d.max_degree(),
        l.loops,
        l.gap_bits,
        d.hubs(),
        d.hub_lines(),
        d.range_nodes(),
        list(d.bucket_lists()),
        list(d.bucket_entries()),
        list(d.range_entries()),
        or_null(in_lists.map(|i| u64::from(i.max_degree))),
        or_null(in_lists.map(|i| i.data_bytes)),
    )
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let usage = "usage: container_sample write|list PATH";
    let (mode, path) = (args.next().ok_or(usage)?, args.next().ok_or(usage)?);
    let path = Path::new(&path);
    match mode.to_str() {
        Some("write") => write(path)?,
        Some("list") => {}
        _ => return Err(usage.into()),
    }
    std::io::stdout().lock().write_all(list(path).as_bytes())?;
    Ok(())
}
