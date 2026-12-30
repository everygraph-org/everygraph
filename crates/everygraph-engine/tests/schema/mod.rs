// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The planner's documents checked against the closed schemas of `docs/ux-contract.md`
//! (`everygraph_fixtures::schema`), with the words `everygraph-host` writes stood in.

use serde_json::Value;

pub use everygraph_fixtures::schema::errors as schema_errors;

/// Checks `doc` against the closed schema `urn:everygraph:schema:NAME`, where `NAME` is
/// a name, its version and a JSON pointer into it, if any (`plan:1#/$defs/phase`). The
/// engine's plan and error documents hold data only: the words `everygraph-host` writes
/// stand in empty ([`worded`]).
pub fn check_schema(name: &str, doc: &Value) {
    let doc = match name {
        "plan:1" => worded_plan(doc),
        "error:1" => worded(doc),
        _ => doc.clone(),
    };
    let errors = schema_errors(name, &doc);
    assert!(errors.is_empty(), "{name}: {errors:?}\n{doc}");
}

/// The engine's plan document `doc` with the words `everygraph-host` writes, empty:
/// the reasons of the regime and the read mode, the note on the header, each step's work, and
/// the refusal's.
fn worded_plan(doc: &Value) -> Value {
    let mut doc = doc.clone();
    let regime = &mut doc["regime"];
    regime["reason"] = "".into();
    regime["read_mode_reason"] = if regime["read_mode_because"].is_null() {
        Value::Null
    } else {
        "".into()
    };
    if !doc["detected"].is_null() {
        doc["detected"]["header"]["note"] = Value::Null;
    }
    let steps = doc.get_mut("steps").and_then(Value::as_array_mut);
    for step in steps.into_iter().flatten() {
        step["work"] = if step["how"].is_null() {
            Value::Null
        } else {
            "".into()
        };
    }
    if !doc["refusal"].is_null() {
        doc["refusal"] = worded(&doc["refusal"]);
    }
    doc
}

/// The engine's error document `doc` with the words `everygraph-host` writes, empty:
/// its message, why, reason and a way forward for each of `cause.ways`.
fn worded(doc: &Value) -> Value {
    let mut doc = doc.clone();
    doc["message"] = "".into();
    doc["why"] = "".into();
    if doc["error"] == "Unsupported" && doc.get("reason").is_none() {
        doc["reason"] = "".into();
    }
    let ways: Vec<Value> = doc["cause"]["ways"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|w| {
            let mut way = serde_json::json!({"command": "", "python": "", "note": ""});
            if let Some(b) = w["needs_bytes"].as_u64() {
                way["needs_bytes"] = b.into();
            }
            way
        })
        .collect();
    doc["ways_forward"] = ways.into();
    doc
}
