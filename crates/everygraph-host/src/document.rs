// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The plan documents both surfaces print (`docs/ux-contract.md` § 3.6), with their
//! words: the engine's document holds the data, and this module writes the keys that
//! say it to people, `regime.reason`, `regime.read_mode_reason`,
//! `regime.read_again.reason`, each step's `work`, `output.unkept.reason`, `detected.header.note`
//! and the words of the refusal ([`message::refusal`]).

use everygraph_engine::planner::{BuildPlan, BuildSite, Plan};
use serde_json::{Map, Value};

use crate::message::{self, PythonCall};
use crate::reading::Reading;

/// The plan document of `plan`, with its words.
///
/// # Panics
///
/// Never: the engine's plan document is JSON.
#[must_use]
pub fn plan(plan: &Plan) -> Value {
    let engine: Value = serde_json::from_str(&plan.to_json()).expect("a plan document is JSON");
    let opening = message::opening(engine["graph"]["path"].as_str());
    worded(engine, PythonCall::of(plan.call(), &opening))
}

/// `doc` with the nodes `nodes` gives, by parameter, as the caller gave them, in place of
/// their numbers in the graph: `parameters` and the headline of `explain` show what was
/// typed.
pub fn typed<'a>(doc: &mut Value, nodes: impl IntoIterator<Item = (&'a str, Value)>) {
    for (name, node) in nodes {
        if let Some(value) = doc["parameters"].get_mut(name) {
            *value = node;
        }
    }
}

/// The plan document of the build `plan` of an input of this `reading`, with what `site` says of it,
/// and its words; `again` is the call as the ways of its refusal write it again
/// (`build::Asked::again`).
///
/// # Panics
///
/// Never: the engine's plan document is JSON.
#[must_use]
pub fn build(plan: &BuildPlan, site: &BuildSite<'_>, reading: &Reading, again: &str) -> Value {
    let engine = serde_json::from_str(&plan.to_json(site)).expect("a plan document is JSON");
    let mut document = worded(engine, PythonCall::Written(again));
    if let Some(header) = document["detected"]["header"].as_object_mut() {
        header.insert("note".to_owned(), reading.note().into());
    }
    document
}

/// The engine's plan document `engine`, with its words, for a call asked as `asked`.
#[must_use]
pub fn worded(mut engine: Value, asked: PythonCall<'_>) -> Value {
    let regime = &engine["regime"];
    let ratio = regime["ratio"].as_f64().unwrap_or(0.0);
    let build = engine["operation"] == "ingest";
    let reason = message::regime_because(&regime["because"], ratio, build);
    let read = message::read_because(&regime["read_mode_because"]);
    engine["regime"] = after(&engine["regime"], "name", "reason", reason.into());
    engine["regime"] = after(
        &engine["regime"],
        "read_mode",
        "read_mode_reason",
        read.into(),
    );
    if let Some(steps) = engine.get_mut("steps").and_then(Value::as_array_mut) {
        for step in steps.iter_mut() {
            let work = message::work(&step["how"]);
            *step = after(step, "memory_bytes", "work", work.into());
        }
    }
    if let Some(reason) = message::read_again(&engine) {
        engine["regime"]["read_again"]["reason"] = reason.into();
    }
    if let Some(reason) = message::will_not_keep(&engine) {
        engine["output"]["unkept"] =
            after(&engine["output"]["unkept"], "code", "reason", reason.into());
    }
    if !engine["refusal"].is_null() {
        engine["refusal"] = message::refusal(&engine["refusal"], asked);
    }
    engine
}

/// `object` with `key` set to `value` after the key `before`.
fn after(object: &Value, before: &str, key: &str, value: Value) -> Value {
    let mut out = Map::new();
    for (k, v) in object.as_object().into_iter().flatten() {
        out.insert(k.clone(), v.clone());
        if k == before {
            out.insert(key.to_owned(), value.clone());
        }
    }
    Value::Object(out)
}
