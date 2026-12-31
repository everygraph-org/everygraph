// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The manifest as JSON (R-5), and the checks of R-7 that choose the kept phases a run
//! uses.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use everygraph_core::hex;
use everygraph_format::container::Input;
use everygraph_io::now_ns;
use serde_json::{Map, Value, json};

use super::hash::{file_hash, graph_hash};
use super::{
    Call, Done, JobError, KeptFile, Leftover, Manifest, PLAIN, Restart, Spec, Store, VERSIONS,
};
use crate::build::{BuildPhase, Progress, Regime, Report};
use crate::text::{Remarks, Word};

/// The name of this computer, as the manifest's `owner` records it.
fn host() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .ok()
        .or_else(|| std::env::var("COMPUTERNAME").ok())
        .or_else(|| std::env::var("HOSTNAME").ok())
        .map_or_else(String::new, |h| h.trim().to_owned())
}

fn version(phase: BuildPhase) -> u64 {
    VERSIONS
        .iter()
        .find(|(p, _)| *p == phase)
        .map_or(0, |(_, v)| *v)
}

fn phase_named(name: &str) -> Option<BuildPhase> {
    [
        BuildPhase::Reading,
        BuildPhase::Identifiers,
        BuildPhase::Building,
        BuildPhase::Checking,
    ]
    .into_iter()
    .find(|p| p.name() == name)
}

impl Manifest {
    pub(super) fn new(spec: &Spec, fingerprint: u128) -> Self {
        Self {
            fingerprint: format!("{fingerprint:032x}"),
            operation: spec.operation.to_owned(),
            parameters: spec.parameters.clone(),
            call: spec.call.clone(),
            engine: format!("everygraph {}", env!("CARGO_PKG_VERSION")),
            versions: VERSIONS
                .iter()
                .map(|(p, v)| (p.name().to_owned(), *v))
                .collect(),
            input: spec.input.clone(),
            output: spec.output.clone(),
            partial: None,
            plain: None,
            done: Vec::new(),
            budget_bytes: spec.budget_bytes,
            threads: spec.threads,
            started: now_ns().unwrap_or(0),
            stopped: None,
            owner: Some((host(), std::process::id())),
        }
    }

    /// The kept files: the plain copy, and those of the finished phases.
    pub(super) fn files(&self) -> impl Iterator<Item = &KeptFile> {
        (self.plain.iter()).chain(self.done.iter().flat_map(|d| &d.files))
    }

    /// The plain copy of a compressed input, kept alone or by `identifiers`.
    pub(super) fn copy(&self) -> Option<&KeptFile> {
        self.files().find(|file| file.name == PLAIN)
    }

    pub(super) fn to_json(&self) -> Value {
        let file = |f: &KeptFile| json!({"name": f.name, "bytes": f.bytes, "hash": f.hash});
        let input = &self.input;
        let phases: Vec<Value> = [
            BuildPhase::Reading,
            BuildPhase::Identifiers,
            BuildPhase::Building,
        ]
        .into_iter()
        .map(|phase| match self.done.iter().find(|d| d.phase == phase) {
            Some(d) => json!({
                "name": phase.name(),
                "state": "done",
                "finished": d.finished,
                "elapsed_seconds": d.elapsed_seconds,
                "detail": d.detail,
                "layout": d.layout,
                "files": d.files.iter().map(file).collect::<Vec<_>>(),
            }),
            None => json!({"name": phase.name()}),
        })
        .collect();
        json!({
            "schema": 1,
            "fingerprint": self.fingerprint,
            "operation": self.operation,
            "parameters": self.parameters,
            "call": {"python": self.call.python, "command": self.call.command},
            "engine": self.engine,
            "phase_versions": self.versions.iter().map(|(k, v)| (k.clone(), Value::from(*v))).collect::<Map<String, Value>>(),
            "input": {
                "path": input.name,
                "bytes": input.bytes,
                "modified": input.modified,
                "sample_hash": format!("{}:{}", input.algorithm, hex(&input.digest)),
            },
            "output": {
                "path": self.output,
                "partial": self.partial.as_ref().map(|p| p.display().to_string()),
            },
            "plain": self.plain.as_ref().map(file),
            "phases": phases,
            "budget_bytes": self.budget_bytes,
            "threads": self.threads,
            "deterministic": true,
            "started": self.started,
            "stopped": self.stopped,
            "owner": self.owner.as_ref().map(|(host, pid)| json!({"host": host, "pid": pid})),
        })
    }

    /// The manifest in `bytes`; `None` for anything else, which a run never trusts.
    pub(super) fn parse(bytes: &[u8]) -> Option<Self> {
        let v: Value = serde_json::from_slice(bytes).ok()?;
        if v["schema"] != 1 {
            return None;
        }
        let text = |v: &Value| v.as_str().map(str::to_owned);
        let int = |v: &Value| v.as_i64();
        let count = |v: &Value| v.as_u64();
        let file = |f: &Value| {
            Some(KeptFile {
                name: text(&f["name"])?,
                bytes: count(&f["bytes"])?,
                hash: text(&f["hash"])?,
            })
        };
        let plain = match &v["plain"] {
            Value::Null => None,
            kept => Some(file(kept).filter(|f| f.name == PLAIN)?),
        };
        let input = &v["input"];
        let (algorithm, digest) = input["sample_hash"].as_str()?.split_once(':')?;
        let digest = (0..digest.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(digest.get(i..i + 2)?, 16).ok())
            .collect::<Option<Vec<u8>>>()?;
        let mut done = Vec::new();
        for p in v["phases"].as_array()? {
            if p["state"] != "done" {
                continue;
            }
            let files = p["files"]
                .as_array()?
                .iter()
                .map(file)
                .collect::<Option<Vec<_>>>()?;
            done.push(Done {
                phase: phase_named(p["name"].as_str()?)?,
                finished: int(&p["finished"])?,
                elapsed_seconds: p["elapsed_seconds"].as_f64()?,
                detail: p["detail"].as_object()?.clone(),
                layout: p["layout"].as_object()?.clone(),
                files,
            });
        }
        let owner = match &v["owner"] {
            Value::Null => None,
            o => Some((text(&o["host"])?, u32::try_from(count(&o["pid"])?).ok()?)),
        };
        Some(Self {
            fingerprint: text(&v["fingerprint"])?,
            operation: text(&v["operation"])?,
            parameters: v["parameters"]
                .as_object()?
                .iter()
                .map(|(k, v)| Some((k.clone(), text(v)?)))
                .collect::<Option<_>>()?,
            call: Call {
                python: text(&v["call"]["python"])?,
                command: text(&v["call"]["command"])?,
            },
            engine: text(&v["engine"])?,
            versions: v["phase_versions"]
                .as_object()?
                .iter()
                .map(|(k, v)| Some((k.clone(), count(v)?)))
                .collect::<Option<_>>()?,
            input: Input {
                name: text(&input["path"])?,
                bytes: count(&input["bytes"])?,
                modified: int(&input["modified"]),
                algorithm: algorithm.to_owned(),
                digest,
            },
            output: text(&v["output"]["path"])?,
            partial: text(&v["output"]["partial"]).map(PathBuf::from),
            plain,
            done,
            budget_bytes: count(&v["budget_bytes"])?,
            threads: usize::try_from(count(&v["threads"])?).ok()?,
            started: int(&v["started"])?,
            stopped: int(&v["stopped"]),
            owner,
        })
    }

    /// When the run that wrote this stopped: its stop, else its last phase, else its
    /// start (a hard stop records nothing).
    pub(super) fn stopped_at(&self) -> i64 {
        self.stopped
            .or_else(|| self.done.iter().map(|d| d.finished).max())
            .unwrap_or(self.started)
    }
}

fn order(phase: BuildPhase) -> usize {
    match phase {
        BuildPhase::Reading => 0,
        BuildPhase::Identifiers => 1,
        BuildPhase::Building => 2,
        BuildPhase::Checking => 3,
    }
}

/// The first phase of the checkpoint that holds `phase`: `reading` and `identifiers`
/// are kept together, since what `reading` makes is the dictionary's to keep.
fn checkpoint_start(phase: BuildPhase) -> BuildPhase {
    match phase {
        BuildPhase::Identifiers => BuildPhase::Reading,
        other => other,
    }
}

/// What a run uses of the work kept before.
pub(super) struct Usable {
    pub(super) done: Vec<Done>,
    pub(super) partial: Option<PathBuf>,
    pub(super) plain: Option<KeptFile>,
    /// Why the other phases are not used.
    pub(super) restarts: Vec<Restart>,
}

/// The phases of `old` that a run under `budget` can use, with its partial graph and the
/// plain copy no phase keeps, and why the others cannot be (R-7, the checks after the
/// input's identity, in order).
pub(super) fn usable<F: Store>(
    store: &F,
    dir: &Path,
    old: &Manifest,
    budget: u64,
    progress: &dyn Progress,
) -> Result<Usable, JobError> {
    let mut done = old.done.clone();
    done.sort_by_key(|d| order(d.phase));
    // Only a prefix of phases can be used, and only whole checkpoints.
    let prefix = done
        .iter()
        .enumerate()
        .take_while(|(i, d)| order(d.phase) == *i)
        .count();
    done.truncate(prefix);
    let mut restarts = Vec::new();
    let mut cut = |done: &mut Vec<Done>, at: usize, why: fn(BuildPhase) -> Restart| {
        let start = checkpoint_start(done[at].phase);
        done.retain(|d| order(d.phase) < order(start));
        restarts.push(why(start));
    };
    let versions: BTreeMap<&str, u64> =
        old.versions.iter().map(|(k, v)| (k.as_str(), *v)).collect();
    if let Some(at) = done
        .iter()
        .position(|d| versions.get(d.phase.name()) != Some(&version(d.phase)))
    {
        cut(&mut done, at, Restart::Version);
    }
    if let Some(at) = done.iter().position(|d| {
        d.layout
            .get("memory_bytes")
            .and_then(Value::as_u64)
            .is_some_and(|needs| needs > budget)
    }) {
        cut(&mut done, at, Restart::Layout);
    }
    if let Some(at) = done.iter().position(|d| {
        d.files.iter().any(|f| {
            let graph = d.phase == BuildPhase::Building;
            let path = if graph {
                PathBuf::from(&f.name)
            } else {
                dir.join(&f.name)
            };
            let found = if graph {
                graph_hash(store, &path, Some(progress))
            } else {
                file_hash(store, &path, progress)
            };
            found.ok() != Some((f.bytes, f.hash.clone()))
        })
    }) {
        cut(&mut done, at, Restart::Missing);
    }
    let plain = old.plain.clone().filter(|f| {
        versions.get(BuildPhase::Reading.name()) == Some(&version(BuildPhase::Reading))
            && file_hash(store, &dir.join(&f.name), progress).ok()
                == Some((f.bytes, f.hash.clone()))
    });
    if progress.stopped() {
        let mut kept: Vec<BuildPhase> = old.done.iter().map(|d| d.phase).collect();
        kept.sort_by_key(|p| order(*p));
        let bytes = (old.files())
            .filter(|f| Some(Path::new(&f.name)) != old.partial.as_deref())
            .map(|f| f.bytes)
            .sum();
        return Err(JobError::Stopped(Leftover {
            kept,
            copy: old.copy().is_some(),
            scratch: Some(dir.to_path_buf()),
            bytes,
            partial: old.partial.clone(),
        }));
    }
    // `reading` alone keeps nothing: it is used only with `identifiers`.
    if done.len() == 1 {
        done.clear();
    }
    let partial = old
        .partial
        .clone()
        .filter(|_| done.iter().any(|d| d.phase == BuildPhase::Building));
    Ok(Usable {
        done,
        partial,
        plain,
        restarts,
    })
}

pub(super) fn report_json(r: &Report) -> Map<String, Value> {
    let regime = match r.regime {
        Regime::InMemory => "in-memory",
        Regime::OnDisk => "on-disk",
    };
    let v = json!({
        "rows": r.rows, "rejected": r.rejected, "dropped_self_loops": r.dropped_self_loops,
        "dropped_duplicates": r.dropped_duplicates, "merged": r.merged, "edges": r.edges,
        "self_loops": r.self_loops, "repeated": r.repeated, "pairs": r.pairs,
        "nodes": r.nodes, "types": r.types, "isolates": r.isolates, "entries": r.entries, "events": r.events,
        "events_bytes": r.events_bytes, "multiplicity_max": r.multiplicity_max,
        "in_adjacency": r.in_adjacency, "regime": regime, "buckets": r.buckets,
        "remarks": remarks_json(&r.remarks),
    });
    v.as_object().cloned().unwrap_or_default()
}

pub(super) fn remarks_json(r: &Remarks) -> Value {
    json!({
        "comments": r.comments, "rules": r.rules, "first_rule": r.first_rule,
        "leading_zeros": r.leading_zeros, "not_utf8": r.not_utf8,
        "not_utf8_line": r.not_utf8_line, "rounded_weights": r.rounded_weights,
        "truncated_times": r.truncated_times, "missing_as_nodes": r.missing_as_nodes,
        "first_missing": r.first_missing.map(|word| word.as_str().to_owned()),
        "missing_cells": r.missing_cells, "lowered": r.lowered,
    })
}

/// The remarks of a phase's `detail`.
pub(super) fn remarks_of(detail: &Map<String, Value>) -> Remarks {
    let count = |key: &str| detail.get("remarks").and_then(|r| r[key].as_u64());
    let n = |key: &str| count(key).unwrap_or(0);
    let first_missing = detail
        .get("remarks")
        .and_then(|r| r["first_missing"].as_str());
    Remarks {
        comments: n("comments"),
        rules: n("rules"),
        first_rule: count("first_rule"),
        leading_zeros: n("leading_zeros"),
        not_utf8: n("not_utf8"),
        not_utf8_line: count("not_utf8_line"),
        rounded_weights: n("rounded_weights"),
        truncated_times: n("truncated_times"),
        missing_as_nodes: n("missing_as_nodes"),
        first_missing: first_missing.map(|word| Word::of(word.as_bytes())),
        missing_cells: counted(detail.get("remarks").map(|r| &r["missing_cells"])),
        lowered: (detail.get("remarks")).is_some_and(|r| r["lowered"] == json!(true)),
    }
}

/// The names of `list`, each with its count.
fn counted(list: Option<&Value>) -> Vec<(String, u64)> {
    (list.and_then(Value::as_array).into_iter().flatten())
        .filter_map(|of| Some((of[0].as_str()?.to_owned(), of[1].as_u64()?)))
        .collect()
}

pub(super) fn report_of(d: &Map<String, Value>) -> Report {
    let n = |key: &str| d.get(key).and_then(Value::as_u64).unwrap_or(0);
    Report {
        rows: n("rows"),
        rejected: n("rejected"),
        dropped_self_loops: n("dropped_self_loops"),
        dropped_duplicates: n("dropped_duplicates"),
        merged: n("merged"),
        edges: n("edges"),
        self_loops: n("self_loops"),
        repeated: n("repeated"),
        pairs: n("pairs"),
        nodes: n("nodes"),
        types: counted(d.get("types")),
        isolates: n("isolates"),
        entries: n("entries"),
        events: n("events"),
        events_bytes: n("events_bytes"),
        multiplicity_max: n("multiplicity_max"),
        in_adjacency: d.get("in_adjacency").and_then(Value::as_bool) == Some(true),
        regime: if d.get("regime").and_then(Value::as_str) == Some("on-disk") {
            Regime::OnDisk
        } else {
            Regime::InMemory
        },
        buckets: usize::try_from(n("buckets")).unwrap_or(usize::MAX),
        remarks: remarks_of(d),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A job that goes on says what its first run counted, each count its own.
    #[test]
    fn remarks_are_kept_as_they_are() {
        let remarks = Remarks {
            comments: 1,
            rules: 9,
            first_rule: Some(2),
            leading_zeros: 2,
            not_utf8: 3,
            not_utf8_line: Some(4),
            rounded_weights: 5,
            truncated_times: 6,
            missing_as_nodes: 7,
            first_missing: Some(Word::of(b"NULL")),
            missing_cells: vec![("-".to_owned(), 0), ("NA".to_owned(), 8)],
            lowered: true,
        };
        for remarks in [remarks, Remarks::default()] {
            let detail = json!({ "remarks": remarks_json(&remarks) });
            assert_eq!(remarks_of(detail.as_object().unwrap()), remarks);
        }
    }
}
