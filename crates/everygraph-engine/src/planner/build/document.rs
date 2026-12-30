// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The plan document of a build (`docs/ux-contract.md` § 3.6).

use everygraph_core::{FileBytes, budget_for};
use everygraph_ingest::build::{self, Duplicates, Files, Room, Sample, SelfLoops};
use everygraph_ingest::text::{Compression, Decimal, IdType, Layout, TimeUnit, Times};
use serde_json::{Value, json};

use super::{BuildInput, BuildPlan, BuildSite, INGEST, PHASES};
use crate::planner::document::{estimate, holders_json, machine_json, origin, to_f64};
use crate::planner::{Estimate, Origin, Refusal, Stage};

/// Whether `sample` was read from the input. Rows with no identifier were not: they are
/// a model's guess, of a compressed input before its plain copy is written.
fn read(sample: &Sample) -> bool {
    sample.distinct() > 0 || sample.rows == 0
}

/// The end of a range that nothing bounds: an estimate's `low` and `high` are numbers
/// (§ 3.6), so a figure of an input that was not read claims no more than 0 and this.
const NO_BOUND: u64 = u64::MAX;

/// The basis of the peak of a build that takes all of its budget (P-7).
const BUDGET: &str = "budget";

/// What the first line of a text read as `layout` was taken for, with the first of its names;
/// null for what `is_text` is not.
fn header(layout: &Layout, is_text: bool) -> Option<Value> {
    let names = layout.header.as_ref();
    is_text.then(|| {
        json!({
            "names": names.map(|names| &names[..names.len().min(OTHERS)]),
            "first_row": layout.first_row,
            "from": layout.first_line.name(),
        })
    })
}

/// The most columns that are not read of which the document has the names: a table of very many
/// makes no document of them.
const OTHERS: usize = 100;

/// The columns of the input that is read as `layout`: those that are read, then the first of
/// the others.
fn columns(layout: &Layout) -> Vec<Value> {
    let time = layout.times.map(|times| match times {
        Times::Numbers => "int64",
        Times::Since1970(TimeUnit::Nanoseconds) => "timestamp[ns]",
        Times::Since1970(_) | Times::Dates | Times::As(_) => "timestamp[us]",
    });
    let read = [
        ("source", Some(layout.source), None),
        ("target", Some(layout.target), None),
        ("weight", layout.weight, Some("float64")),
        ("time", layout.time, time),
        ("source_type", layout.types.map(|[of, _]| of), None),
        ("target_type", layout.types.map(|[_, of]| of), None),
    ];
    let is_read = |at: &usize| read.iter().any(|&(_, read, _)| read == Some(*at));
    let others = (0..layout.columns).filter(|at| !is_read(at)).take(OTHERS);
    let others: Vec<_> = others.map(|at| ("ignored", Some(at), None)).collect();
    (read.iter().chain(&others))
        .filter_map(|&(role, at, kind)| {
            let mut column = json!({"name": layout.column_name(at?), "role": role});
            if let Some(kind) = kind {
                column["type"] = json!(kind);
            }
            Some(column)
        })
        .collect()
}

/// The rows of the input (P-7): exact when the sample is the whole input, or when its files
/// declare them, else the sample's rows in every block; of an input not read, the model's
/// figure with no range.
fn rows(sample: &Sample) -> Value {
    let [low, high] = sample.between;
    let basis = match high {
        NO_BOUND => "model",
        high if high == low => "exact",
        _ => "sampled",
    };
    json!({"value": sample.rows, "low": low, "high": high, "basis": basis})
}

/// The distinct identifiers of the input (P-7): at least those of the sample, at most two
/// a row and those of the table of nodes, and as many in each block as in the sample, or what
/// the headers of its files name where no row was read; of an input not read, those of the
/// model's guess, with no range.
fn distinct(sample: &Sample, declared: bool) -> Value {
    if !declared && !read(sample) {
        let value = to_f64(sample.clone().guess_taken().nodes());
        return json!({"value": value, "low": 0, "high": NO_BOUND, "basis": "model"});
    }
    let low = to_f64(sample.distinct());
    let most = sample.rows.saturating_mul(2);
    let high = to_f64(most.saturating_add(sample.node_rows)).max(low);
    let (value, basis) = if read(sample) {
        (low * to_f64(sample.blocks), "sampled")
    } else {
        (to_f64(sample.nodes()), "model")
    };
    json!({"value": value.clamp(low, high), "low": low, "high": high, "basis": basis})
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
    /// its checkpoint: until then only its budget bounds it, which is its high end, and its
    /// value is what the sample shows. Where that is no less than the budget, the build takes
    /// all of it, and the basis is `budget`. A refused plan's value is the least it
    /// needs, its high end that or the budget. The scratch and the output are what the
    /// [files](Self::room_on_disk) of the build take. Of an input not read, they have no high
    /// end. Of a read that its graph file serves, each is exact ([`served`](Self::served)).
    #[must_use]
    pub fn estimates(&self) -> [Estimate; 3] {
        if let Some((_, output)) = self.served {
            return [self.peak_bytes(), 0, output].map(Estimate::exact);
        }
        let read = read(&self.input.sample);
        let basis = if read { "sampled" } else { "model" };
        let low = self.stages.iter().map(Stage::least).max().unwrap_or(0);
        let peak = if self.fits() {
            let shown = self.sampled_peak().max(low);
            Estimate {
                value: shown.min(self.budget),
                low,
                high: self.budget,
                basis: if shown < self.budget { basis } else { BUDGET },
            }
        } else {
            Estimate {
                value: self.peak_bytes(),
                low,
                high: self.peak_bytes().max(self.budget),
                basis,
            }
        };
        let room = self.room_on_disk();
        let files = |of: fn(Files) -> u64| {
            let (low, high) = (of(room.least), room.most.map_or(NO_BOUND, of));
            Estimate {
                value: of(room.likely).clamp(low, high),
                low,
                high,
                basis,
            }
        };
        [peak, files(|f| f.scratch), files(|f| f.output)]
    }

    /// What the files of the build take on their disks.
    #[must_use]
    pub fn room_on_disk(&self) -> Room {
        let BuildInput { sample, options } = &self.input;
        let ledger = (self.ledger(), self.machine.pages);
        build::files(sample, options, ledger, self.resident())
    }

    /// The budget of what its largest stage holds by the sample, or of an input not read, by the
    /// model's guess.
    fn sampled_peak(&self) -> u64 {
        let BuildInput { sample, options } = &self.input;
        let pages = self.machine.pages;
        let needs = build::needs(&sample.clone().guess_taken(), options, self.ledger(), pages);
        budget_for(needs.sampled(pages), self.threads.get(), FileBytes::NONE)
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
                // A column may have such a name.
                let column = [
                    "source",
                    "target",
                    "weight",
                    "time",
                    "source_type",
                    "target_type",
                ];
                let column = column.contains(&&*key);
                let value = match value.as_str() {
                    "true" if !column => json!(true),
                    "false" if !column => json!(false),
                    _ => json!(value),
                };
                (key, value)
            })
            .collect();
        // Of the two columns that are two types of node or have the types beside them, or that may be
        // two types and were read as one set.
        let types = layout.node_types.as_ref().map(|types| &types.names);
        let nodes = (types.is_some() || layout.types.is_some() || layout.one_set).then(|| {
            let names = |ends: [usize; 2]| ends.map(|at| layout.column_name(at));
            let columns = names([layout.source, layout.target]);
            json!({"types": types, "types_from": layout.types.map(names), "columns": columns})
        });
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
            scratch_place["on_output_disk"] = json!(site.one_disk);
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
        let mut input = json!({
            "path": site.input.display().to_string(),
            "bytes": site.input_bytes,
            "format": if site.parquet_files.is_some() { "parquet" } else { "text" },
            "compression": match layout.compression {
                Compression::None => "none",
                Compression::Gzip => "gzip",
                Compression::Zstd => "zstd",
            },
            "rows": rows(sample),
        });
        if let Some(files) = site.parquet_files {
            input["files"] = json!(files);
        }
        if let (Some(path), Some(nodes)) = (site.nodes, &layout.nodes) {
            input["nodes"] = json!({
                "path": path.display().to_string(),
                "rows": nodes.rows,
                "column": nodes.columns[nodes.id],
            });
        }
        json!({
            "schema": 1,
            "operation": INGEST,
            "parameters": parameters,
            "call": {"python": site.python, "command": site.command},
            "input": input,
            "graph": null,
            "detected": {
                "header": header(layout, site.parquet_files.is_none()),
                "ids": {
                    "kind": match layout.all_ids() {
                        IdType::String => "text",
                        IdType::Hex => "hex",
                        _ => "integer",
                    },
                    "note": layout.ids_said(),
                    "distinct": distinct(sample, site.parquet_files.is_some()),
                },
                "nodes": nodes,
                "edges": {
                    "directed": graph.directed,
                    "directed_from": site.directed_from.name(),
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
                "columns": columns(layout),
                "numbers": layout.numbers.as_ref().map(|numbers| json!({
                    "decimal": numbers.decimal.map(Decimal::name),
                    "currency": numbers.currency,
                })),
                "comments": {
                    "lines": layout.comments.lines,
                    "first": layout.comments.first,
                    "may_be_rows": layout.comments.may_be_rows,
                },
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
