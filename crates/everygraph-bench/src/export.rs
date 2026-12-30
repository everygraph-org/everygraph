// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `everygraph-bench export`: the raw CSR that reference tools read, written from a graph
//! file with the product's reader (`bench/README.md`, "Inputs").
//!
//! A raw CSR is a directory: `offsets.u64` (n + 1 little-endian offsets), `targets.u32`
//! (the lists, each strictly increasing, without self-loops) and `meta.json`, written
//! last. Node ids are the graph file's dense ids, except where isolated nodes are
//! dropped: the others then keep their order.

use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use everygraph_core::{ByteSource, Memory, NodeId};
use everygraph_format::adjacency::{self, Adjacency, AdjacencyIndex, Batch};
use everygraph_ingest::build::{IN_DATA, IN_INDEX, OUT_DATA, OUT_INDEX};
use everygraph_ingest::graph::Graph;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::matrix::cell::{budget, open_graph};

/// The `format` of `meta.json`.
pub const FORMAT: &str = "everygraph-bench-csr";

/// Entries decoded at a time, about.
const BATCH: usize = 1 << 16;

/// Which lists of the graph an export holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Lists {
    /// The out-lists; of an undirected graph, the symmetric lists.
    Out,
    /// The in-lists of a directed graph.
    In,
    /// The union of the out- and in-lists: the undirected projection, symmetric.
    Both,
}

impl Lists {
    fn name(self) -> &'static str {
        match self {
            Self::Out => "out",
            Self::In => "in",
            Self::Both => "both",
        }
    }
}

/// One export the specs read, `<data>/export/<name>`, from
/// `<data>/<dataset>/<dataset>.eg`.
#[derive(Clone, Copy, Debug)]
pub struct Named {
    /// The directory name under `<data>/export`.
    pub name: &'static str,
    /// The registry dataset whose graph file it reads.
    pub dataset: &'static str,
    /// Its lists.
    pub lists: Lists,
    /// Whether nodes without an entry are dropped.
    pub drop_isolated: bool,
}

const fn named(name: &'static str, dataset: &'static str, lists: Lists) -> Named {
    Named {
        name,
        dataset,
        lists,
        drop_isolated: false,
    }
}

/// The exports the specs under `bench/specs/` read.
pub const NAMED: &[Named] = &[
    named("lj", "com-livejournal", Lists::Out),
    named("orkut", "com-orkut", Lists::Out),
    named("friendster", "com-friendster", Lists::Out),
    named("roadnet-ca", "roadnet-ca", Lists::Out),
    named("web-google", "web-google", Lists::Both),
    named("forest-20", "forest-20", Lists::Out),
    named("rmat-20-a570", "rmat-20-a570", Lists::Out),
    named("europe-osm", "europe-osm", Lists::Out),
    named("web-google-out", "web-google", Lists::Out),
    named("sx-stackoverflow-out", "sx-stackoverflow", Lists::Out),
    named("twitter-sym", "twitter-2010", Lists::Both),
    named("twitter-dir", "twitter-2010", Lists::Out),
    named("twitter-dir-in", "twitter-2010", Lists::In),
    named("sk-2005-sym", "sk-2005", Lists::Both),
    // Its crawl leaves 5,462 nodes without a link; the reference tools differ on them.
    Named {
        drop_isolated: true,
        ..named("uk-2005", "uk-2005", Lists::Both)
    },
];

/// The export of `name` in [`NAMED`].
#[must_use]
pub fn find(name: &str) -> Option<&'static Named> {
    NAMED.iter().find(|n| n.name == name)
}

impl Named {
    /// Its graph file under the data root `data`.
    #[must_use]
    pub fn graph(&self, data: &Path) -> PathBuf {
        data.join(self.dataset).join(format!("{}.eg", self.dataset))
    }

    /// Its directory under the data root `data`.
    #[must_use]
    pub fn dir(&self, data: &Path) -> PathBuf {
        data.join("export").join(self.name)
    }
}

/// Writes the export of `lists` of the graph file `graph` to the directory `out`, through
/// `out.part`, and returns its `meta.json`. An export already at `out` from the same
/// graph and settings is kept, and its record returned.
///
/// # Errors
///
/// The graph file cannot be opened or decoded, or has no in-lists for [`Lists::In`];
/// `drop_isolated` for lists that are not symmetric; the export cannot be written.
pub fn export(
    graph: &Path,
    lists: Lists,
    drop_isolated: bool,
    out: &Path,
) -> Result<Value, String> {
    let memory = Memory::from(Arc::new(budget(u64::MAX)));
    let g = open_graph(graph, &memory)?;
    let wanted = json!({
        "format": FORMAT,
        "adjacency_sha256": adjacency_hash(&g),
        "lists": lists.name(),
        "drop_isolated": drop_isolated,
    });
    if let Some(meta) = present(out, &wanted) {
        return Ok(meta);
    }
    let bad = |what: &'static str| {
        move |e: &dyn std::fmt::Display| format!("{}: {what}: {e}", graph.display())
    };
    let symmetric = !g.directed() || lists == Lists::Both;
    if drop_isolated && !symmetric {
        // A node without in-entries may still be the target of an out-entry.
        return Err(format!(
            "{}: isolated nodes can be dropped from symmetric lists only",
            graph.display()
        ));
    }
    let unmapped = || format!("{}: the data part is not mapped", graph.display());
    let out_data = g.data().map_err(|e| bad("out-lists")(&e))?;
    let out_bytes = out_data.slice(0..out_data.len()).ok_or_else(unmapped)?;
    let in_data = g.in_data().ok();
    let in_lists = match (g.in_index(), &in_data) {
        (Some(index), Some(d)) => Some((index, d.slice(0..d.len()).ok_or_else(unmapped)?)),
        _ => None,
    };
    let merged;
    let (index, bytes): (&AdjacencyIndex, &[u8]) = match (lists, in_lists) {
        (Lists::Out, _) | (Lists::Both, None) => (g.index(), out_bytes),
        (Lists::In, Some(inn)) => inn,
        (Lists::In, None) => {
            return Err(format!("{}: the graph has no in-lists", graph.display()));
        }
        (Lists::Both, Some((index, bytes))) => {
            let out_adj = Adjacency::new(g.index(), out_bytes).map_err(|e| bad("out-lists")(&e))?;
            let in_adj = Adjacency::new(index, bytes).map_err(|e| bad("in-lists")(&e))?;
            let (encoded, held) =
                adjacency::merge(&out_adj, &in_adj, &memory).map_err(|e| bad("union")(&e))?;
            merged = (encoded, held);
            (&merged.0.index, &merged.0.data[..])
        }
    };
    let adj = Adjacency::new(index, bytes).map_err(|e| bad("lists")(&e))?;
    let renumber = if drop_isolated {
        Some(renumbering(&adj)?)
    } else {
        None
    };
    let part = out.with_extension("part");
    let _ignored = fs::remove_dir_all(&part);
    fs::create_dir_all(&part).map_err(|e| format!("{}: {e}", part.display()))?;
    let counts = write(&adj, renumber.as_deref(), &part)?;
    let meta = json!({
        "format": FORMAT,
        "adjacency_sha256": wanted["adjacency_sha256"],
        "lists": lists.name(),
        "drop_isolated": drop_isolated,
        "n": counts.nodes,
        "entries": counts.entries,
        "directed": !symmetric,
        "symmetric": symmetric,
        "sorted": true,
        "self_loops": false,
        "self_loops_dropped": counts.loops,
        "isolated_dropped": counts.isolated,
        "source": graph.display().to_string(),
    });
    let text = serde_json::to_string_pretty(&meta).map_err(|e| e.to_string())? + "\n";
    fs::write(part.join("meta.json"), text).map_err(|e| format!("{}: {e}", part.display()))?;
    let _ignored = fs::remove_dir_all(out);
    fs::rename(&part, out).map_err(|e| format!("{}: {e}", out.display()))?;
    Ok(meta)
}

/// SHA-256 over the hashes the container records for the adjacency sections: it
/// changes with the lists and only with them.
fn adjacency_hash<S: ByteSource + Sync>(g: &Graph<S>) -> String {
    let mut h = Sha256::new();
    for name in [OUT_INDEX, OUT_DATA, IN_INDEX, IN_DATA] {
        h.update(g.container().get(name).map_or([0; 32], |e| e.hash));
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// The record of a complete export at `out` made as `wanted` says.
fn present(out: &Path, wanted: &Value) -> Option<Value> {
    let meta: Value =
        serde_json::from_str(&fs::read_to_string(out.join("meta.json")).ok()?).ok()?;
    let same = wanted
        .as_object()?
        .iter()
        .all(|(k, v)| meta.get(k) == Some(v));
    same.then_some(meta)
}

/// What [`write`] wrote.
struct Counts {
    nodes: u64,
    entries: u64,
    loops: u64,
    isolated: u64,
}

/// Calls `f` with each node and its list without the node itself, in node order.
fn each_list(
    adj: &Adjacency<'_>,
    mut f: impl FnMut(u32, &[u32]) -> Result<(), String>,
) -> Result<(), String> {
    let (mut batch, mut list) = (Batch::default(), Vec::new());
    let (mut at, n) = (0, adj.index().nodes());
    while at < n {
        at = adj
            .decode_nodes(at..n, BATCH, &mut batch)
            .map_err(|e| format!("the lists from node {at}: {e}"))?;
        for row in batch.iter() {
            let v = row.node.get();
            list.clear();
            list.extend(row.targets.iter().copied().filter(|&u| u != v));
            if list.windows(2).any(|w| w[0] >= w[1]) {
                return Err(format!("the list of node {v} does not increase"));
            }
            f(v, &list)?;
        }
    }
    Ok(())
}

/// The new id of each node, `u32::MAX` for a node without an entry.
fn renumbering(adj: &Adjacency<'_>) -> Result<Vec<u32>, String> {
    let mut ids = Vec::with_capacity(adj.index().nodes() as usize);
    let mut next = 0;
    each_list(adj, |_, list| {
        if list.is_empty() {
            ids.push(u32::MAX);
        } else {
            ids.push(next);
            next += 1;
        }
        Ok(())
    })?;
    Ok(ids)
}

fn write(adj: &Adjacency<'_>, renumber: Option<&[u32]>, dir: &Path) -> Result<Counts, String> {
    let create = |name: &str| {
        let path = dir.join(name);
        File::create(&path)
            .map(|f| BufWriter::with_capacity(1 << 20, f))
            .map_err(|e| format!("{}: {e}", path.display()))
    };
    let (mut offsets, mut targets) = (create("offsets.u64")?, create("targets.u32")?);
    let io = |e: std::io::Error| format!("{}: {e}", dir.display());
    let mut c = Counts {
        nodes: 0,
        entries: 0,
        loops: 0,
        isolated: 0,
    };
    offsets.write_all(&0_u64.to_le_bytes()).map_err(io)?;
    let index = adj.index();
    each_list(adj, |v, list| {
        let degree = index.degree(NodeId::new(v)) as usize;
        c.loops += u64::from(list.len() < degree);
        let new = |u: u32| renumber.map_or(u, |r| r[u as usize]);
        if renumber.is_some_and(|r| r[v as usize] == u32::MAX) {
            c.isolated += 1;
            return Ok(());
        }
        for &u in list {
            targets.write_all(&new(u).to_le_bytes()).map_err(io)?;
        }
        c.nodes += 1;
        c.entries += list.len() as u64;
        offsets.write_all(&c.entries.to_le_bytes()).map_err(io)
    })?;
    offsets.flush().map_err(io)?;
    targets.flush().map_err(io)?;
    Ok(c)
}
