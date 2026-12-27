// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The plan document of a build (`docs/ux-contract.md` § 3.6).

use everygraph_format::adjacency::record_bound;
use everygraph_ingest::build::{self, DirectedFrom, Duplicates, Sample, SelfLoops};
use everygraph_ingest::text::{Compression, IdType};
use serde_json::{Value, json};

use super::{BuildPlan, BuildSite, INGEST, PHASES};
use crate::planner::document::{estimate, holders_json, machine_json, origin, to_f64};
use crate::planner::{Estimate, Origin, Refusal, Stage};

/// Whether `sample` was read from the input. Rows with no identifier were not: they are
/// a model's guess, of a compressed input before its plain copy is written.
fn read(sample: &Sample) -> bool {
    sample.distinct > 0 || sample.rows == 0
}

/// The end of a range that nothing bounds: an estimate's `low` and `high` are numbers
/// (§ 3.6), so a figure of an input that was not read claims no more than 0 and this.
const NO_BOUND: u64 = u64::MAX;

/// The rows of the input (P-7): exact when the sample is the whole input, else the
/// sample's rows in every block; of an input not read, the model's figure with no range.
fn rows(sample: &Sample) -> Value {
    let value = to_f64(sample.rows);
    match (read(sample), sample.blocks <= 1) {
        (true, true) => json!({"value": value, "low": value, "high": value, "basis": "exact"}),
        (true, false) => {
            json!({"value": value, "low": value * 0.7, "high": value * 1.3, "basis": "sampled"})
        }
        (false, _) => json!({"value": value, "low": 0, "high": NO_BOUND, "basis": "model"}),
    }
}

/// The distinct identifiers of the input (P-7): at least those of the sample, at most two
/// a row, and as many in each block as in the sample; of an input not read, one a row of
/// the model's figure, with no range.
fn distinct(sample: &Sample) -> Value {
    if !read(sample) {
        let value = to_f64(sample.rows);
        return json!({"value": value, "low": 0, "high": NO_BOUND, "basis": "model"});
    }
    let low = to_f64(sample.distinct);
    let high = to_f64(sample.rows.saturating_mul(2)).max(low);
    let value = (low * to_f64(sample.blocks)).clamp(low, high);
    json!({"value": value, "low": low, "high": high, "basis": "sampled"})
}

impl BuildPlan {
    /// Why the regime is what it is (P-6): `regime.because`.
    fn because(&self) -> Value {
        if self.served.is_some() {
            json!({"code": "fits"})
        } else if self.in_memory() {
            json!({"code": "build_fits"})
        } else if self.ratio() < 1.0 && self.resident() > 0 {
            // What the build gives the items of the budget, beside the rest of it: less
            // than the items, which are on disk for that.
            json!({"code": "ratio", "bytes": self.resident()})
        } else {
            json!({"code": "ratio"})
        }
    }

    /// The bytes it sorts over the budget (P-6).
    fn ratio(&self) -> f64 {
        to_f64(self.working) / to_f64(self.budget.max(1))
    }

    /// Peak memory, scratch and output, each from the sample, or from a model's guess
    /// where the input was not sampled (P-7, § 3.6). The peak is at least the largest
    /// stage at its least. An admitted build is decided at its cut, as a call admitted to
    /// its checkpoint: until then it holds its budget, which the ledger keeps it within,
    /// so the budget is its value and its high end. A refused plan's value is the least it
    /// needs, its high end that or the budget. The scratch is at most every item; the
    /// output is between the entries' control bytes and a byte each and their records'
    /// bound. Of an input not read, the scratch and the output claim no range. Of a read
    /// that its graph file serves, each is exact ([`served`](Self::served)).
    #[must_use]
    pub fn estimates(&self) -> [Estimate; 3] {
        if let Some((_, output)) = self.served {
            return [self.peak_bytes(), 0, output].map(Estimate::exact);
        }
        let read = read(&self.input.sample);
        let basis = if read { "sampled" } else { "model" };
        let low = self.stages.iter().map(Stage::least).max().unwrap_or(0);
        let (value, high) = if self.fits() {
            (self.budget, self.budget)
        } else {
            (self.peak_bytes(), self.peak_bytes().max(self.budget))
        };
        let peak = Estimate {
            value,
            low,
            high,
            basis,
        };
        let scratch = Estimate {
            value: self.scratch_bytes(),
            low: 0,
            high: if read { self.working } else { NO_BOUND },
            basis,
        };
        let entries = self.entries;
        let bound = record_bound(entries);
        let output = Estimate {
            value: bound,
            low: if read {
                entries.saturating_add(entries.div_ceil(4)).min(bound)
            } else {
                0
            },
            high: if read { bound } else { NO_BOUND },
            basis,
        };
        [peak, scratch, output]
    }

    /// The plan document (`docs/ux-contract.md` § 3.6, `urn:everygraph:schema:plan:1`)
    /// of the build, with what `site` says of it.
    #[must_use]
    pub fn to_json(&self, site: &BuildSite<'_>) -> String {
        let layout = site.layout;
        let graph = &self.input.options.graph;
        let sample = &self.input.sample;
        let regime = if self.in_memory() {
            "in_memory"
        } else {
            "on_disk"
        };
        let parameters: serde_json::Map<String, Value> = build::parameters(graph, layout)
            .into_iter()
            .map(|(key, value)| {
                let value = match value.as_str() {
                    "true" => json!(true),
                    "false" => json!(false),
                    _ => json!(value),
                };
                (key, value)
            })
            .collect();
        let columns: Vec<Value> = [
            ("source", Some(layout.source)),
            ("target", Some(layout.target)),
            ("weight", layout.weight),
            ("time", layout.time),
        ]
        .into_iter()
        .filter_map(|(role, at)| Some(json!({"name": layout.column_name(at?), "role": role})))
        .collect();
        let phases: Vec<Value> = PHASES
            .iter()
            .map(|p| {
                let kept = self.served.is_some() || site.kept.contains(p);
                json!({"name": p.name(), "kept": kept, "regime": regime})
            })
            .collect();
        let [peak, scratch, output] = self.estimates();
        let memory = self.machine.memory;
        let threads_from = self.request.threads.map_or(Origin::Default, |(_, o)| o);
        let mut scratch_place = json!({
            "path": site.scratch.display().to_string(),
            "from": origin(site.scratch_from),
            "memory_backed": site.scratch_storage.is_some_and(|s| s.memory_backed),
        });
        if let Some(s) = site.scratch_storage {
            scratch_place["free_bytes"] = json!(s.free_bytes);
        }
        let mut output_place = json!({
            "path": site.output.map(|p| p.display().to_string()),
            "kind": "graph",
        });
        if let Some(s) = site.output_storage {
            output_place["free_bytes"] = json!(s.free_bytes);
        }
        let mut budget = json!({
            "memory_bytes": self.budget,
            "memory_from": origin(self.budget_from),
            "above_free": memory.is_some_and(|m| self.budget > m.available()),
            "threads": self.threads.get(),
            "threads_asked": self.threads_asked().get(),
            "threads_from": origin(threads_from),
        });
        if let Some(bytes) = self.all_need {
            budget["threads_asked_need_bytes"] = json!(bytes);
        }
        json!({
            "schema": 1,
            "operation": INGEST,
            "parameters": parameters,
            "call": {"python": site.python, "command": site.command},
            "input": {
                "path": site.input.display().to_string(),
                "bytes": site.input_bytes,
                "format": "text",
                "compression": match layout.compression {
                    Compression::None => "none",
                    Compression::Gzip => "gzip",
                    Compression::Zstd => "zstd",
                },
                "rows": rows(sample),
            },
            "graph": null,
            "detected": {
                "ids": {
                    "kind": match layout.ids {
                        IdType::String => "text",
                        IdType::Hex => "hex",
                        _ => "integer",
                    },
                    "distinct": distinct(sample),
                },
                "edges": {
                    "directed": graph.directed,
                    "directed_from": match site.directed_from {
                        DirectedFrom::Caller => "caller",
                        DirectedFrom::Comment(_) => "comment",
                        DirectedFrom::ColumnNames => "column names",
                        DirectedFrom::Default => "default",
                    },
                    "duplicates": match graph.duplicates {
                        Duplicates::Events => "kept as events",
                        Duplicates::Collapse => "collapsed",
                        Duplicates::Sum => "summed",
                    },
                    "self_loops": match graph.self_loops {
                        SelfLoops::Drop => "dropped",
                        SelfLoops::Keep => "kept",
                    },
                },
                "columns": columns,
            },
            "machine": machine_json(&self.machine),
            "budget": budget,
            "regime": {
                "name": regime,
                "because": self.because(),
                "working_bytes": self.working,
                "ratio": self.ratio(),
                // A build writes its graph and reads no graph file.
                "read_mode": null,
                "read_mode_because": null,
                "resident_share": 0,
            },
            "holders": holders_json(&self.stages),
            "measured": null,
            "phases": phases,
            "estimate": {
                "peak_memory_bytes": estimate(peak),
                "scratch_bytes": estimate(scratch),
                "output_bytes": estimate(output),
            },
            "scratch": scratch_place,
            "output": output_place,
            "fits": self.fits(),
            "refusal": self.refusal.as_ref().map(Refusal::document),
        })
        .to_string()
    }
}
