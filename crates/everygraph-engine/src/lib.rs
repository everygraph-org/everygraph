// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The engine: whole-graph operations and queries by name, and the planner that decides how
//! each runs and how a text edge list is built into a graph. It sits above the crates of
//! algorithms (`everygraph-kernels`, `everygraph-community` and `everygraph-query`) and of
//! the build (`everygraph-ingest`, whose holders it plans), and the command line and Python
//! reach every operation and every build through it.
//!
//! What lives here:
//!
//! - The registry (ADR 0032): [`operations`] collects the entries each crate of
//!   algorithms declares beside its kernels (`everygraph_kernels::operation::Entry`),
//!   [`queries`] those that answer about the nodes they are given, and [`call`] makes a call
//!   of one by name, checked against its parameters. The engine has no code per operation: it
//!   dispatches, plans and keeps results through the entries.
//! - [`run`]: a call's run on the lists of a graph file, and its result kept in the file.
//! - [`hints`]: counts of a graph that only its kept results give (the largest
//!   component, the levels of a breadth-first search), for the planner's view of it.
//! - [`represent`]: the representations a call needs that a file may not hold (the
//!   in-lists, the undirected projection, the raw copy), each declared once with its
//!   counted work, and built under the budget.
//! - [`planner`]: how each call runs within its memory budget (regime, decode tier,
//!   threads, access advice, the representations to build), its estimate, its refusal
//!   with the budgets that work, and the plan documents of `docs/ux-contract.md` § 3. The
//!   cost of each kernel is its entry's counted work. [`planner::build`] plans a build
//!   through the same stages and holders, from the holders the build declares
//!   (`everygraph_ingest::build::needs`), and admits it. It reads no file and starts no
//!   thread: the caller probes the machine (`everygraph_io::physical_cores`, `storage`,
//!   `SystemMemoryProbe`).
//!
//! It writes no words for people: its plans, refusals and errors are data, and their
//! documents say why in codes and figures, which `everygraph-host` words on each
//! surface.
//!
//! The crate builds for wasm32, under the portability lists of the core and the
//! allocation rule (`clippy.toml`), as the kernels do.

// `forbid`: the portability and allocation lists in `clippy.toml` cannot be allowed
// away.
#![forbid(
    unsafe_code,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros
)]

use everygraph_core::Memory;
use everygraph_kernels::operation::{
    ArgError, Call, ColumnSpec, Entry, Literal, NodeList, Range, Shape, Type, Value,
};
use everygraph_kernels::result::{Domain, FactSpec, First, Word};
use serde_json::{Value as Json, json};

pub mod hints;
pub mod nearest;
pub mod planner;
pub mod represent;
pub mod run;
pub mod weights;

/// Every operation on a whole graph, in the order the help lists them: each crate's
/// `operations()`.
#[must_use]
pub fn operations() -> Vec<&'static Entry> {
    let mut all = everygraph_kernels::operations();
    all.extend(everygraph_community::operations());
    all
}

/// Every query, in the order the help lists them: an operation that answers about the nodes it
/// is given, from their lists alone (ADR 0021). It is planned, admitted and run as the others.
#[must_use]
pub fn queries() -> Vec<&'static Entry> {
    everygraph_query::operations()
}

/// Every operation and every query that is named `name`.
fn named(name: &str) -> Vec<&'static Entry> {
    let all = operations().into_iter().chain(queries());
    all.filter(|e| e.name == name).collect()
}

/// The operation named `name` that made a result whose key holds `parameters`: the
/// entry whose flag is `true` among them, else the entry of that name without a flag.
#[must_use]
pub fn operation<'p>(
    name: &str,
    parameters: impl IntoIterator<Item = (&'p str, &'p str)>,
) -> Option<&'static Entry> {
    let named = named(name);
    let set: Vec<&str> = parameters
        .into_iter()
        .filter(|(_, v)| *v == "true")
        .map(|(k, _)| k)
        .collect();
    named
        .iter()
        .find(|e| e.flag.is_some_and(|f| set.contains(&f)))
        .or_else(|| named.iter().find(|e| e.flag.is_none()))
        .copied()
}

/// Why a call could not be made.
#[derive(Clone, Debug, PartialEq)]
pub enum CallError {
    /// No operation has this name.
    Operation(String),
    /// Two flags that each select an entry are set.
    Flags(&'static str, &'static str),
    /// Its parameters were not taken.
    Args(ArgError),
}

/// A call of the operation or the query `name` with the parameters `given` by name, the others at
/// their defaults. A flag that selects an entry of this name (`Entry::flag`) reaches that
/// entry when it is set, and the entry without a flag when it is not.
///
/// # Errors
///
/// [`CallError`] for a name no operation has, two flags set, or parameters its entry
/// does not take.
pub fn call<'n>(
    name: &str,
    given: impl IntoIterator<Item = (&'n str, Value)>,
) -> Result<Call, CallError> {
    let named = named(name);
    let mut given: Vec<(&str, Value)> = given.into_iter().collect();
    let mut chosen: Option<&'static Entry> = None;
    for e in &named {
        let Some(flag) = e.flag else { continue };
        if let Some(i) = given.iter().position(|(n, _)| *n == flag) {
            match given.remove(i).1 {
                Value::Bool(true) => match chosen.and_then(|c| c.flag) {
                    Some(other) => return Err(CallError::Flags(other, flag)),
                    None => chosen = Some(e),
                },
                Value::Bool(false) => {}
                _ => return Err(CallError::Args(ArgError::Type(flag))),
            }
        }
    }
    let entry = chosen
        .or_else(|| named.iter().find(|e| e.flag.is_none()).copied())
        .ok_or_else(|| CallError::Operation(name.to_owned()))?;
    entry.call(given).map_err(CallError::Args)
}

/// One operation as the interfaces list it: its entry (name, version, doc line,
/// parameters with their defaults and doc lines, capability sheet), the flags that select
/// the other entries of its name, and its result for a call at its defaults, with a weight
/// column where it takes one: its rows, its columns on an undirected graph and on a directed
/// one with in-lists, and its facts.
#[derive(Clone, Debug)]
pub struct Listed {
    /// The entry a call without a flag reaches.
    pub entry: &'static Entry,
    /// Each flag of its name, a flag parameter (`components(strong=True)`), with the
    /// entry it selects listed the same way, without flags. That entry's doc line is the
    /// flag's.
    pub flags: Vec<(&'static str, Listed)>,
    /// The columns of its result on an undirected graph.
    pub undirected: &'static [ColumnSpec],
    /// The columns of its result on a directed graph whose file holds its in-lists.
    pub directed: &'static [ColumnSpec],
    /// What the rows of its result are.
    pub domain: Domain,
    /// What a person sees first of its result.
    pub first: First,
    /// Whether a graph file keeps its result: that of an undirected graph, and that of a
    /// directed one (`docs/api-sketch.md` § 2.8).
    pub kept: [bool; 2],
    /// The facts its run measures.
    pub facts: &'static [FactSpec],
    /// What the words in the names of its columns count ([`Word`]).
    pub words: &'static [Word],
}

impl Listed {
    /// As the interfaces read it, one JSON object: `name`, `doc`, `domain`; `params`,
    /// each with `name`, `type` (`bool`, `count`, `int`, `real`, `node`, `nodes`,
    /// `choice`, `property`), `choices`, `column` (whether it takes the name of a column of
    /// the edges too), `required`, `default`, `doc`, `range` (its two
    /// ends, `null` for an end at infinity, or `null`) and `range_text`; `rows`, the
    /// parameter that selects the rows of its result, or `null`; `first`, `[end, column]` of what
    /// a person sees first ([`First`]), an end `highest`, `lowest`, `groups` or `order`; `query`,
    /// whether it answers about the nodes that it is given ([`queries`]); `kept`,
    /// whether a file keeps the result of an undirected graph, and of a directed one; `flags`, each
    /// `[flag, the entry it selects, listed the same way]`; `columns` and
    /// `directed_columns`, each `[name, doc]`; `words`, each `[word, what it counts]`; and
    /// `facts`, each `[name, doc]`.
    #[must_use]
    pub fn to_json(&self) -> Json {
        let entry = self.entry;
        let params: Vec<Json> = entry
            .params
            .iter()
            .map(|p| {
                let (ty, choices): (&str, &[&str]) = match p.ty {
                    Type::Bool => ("bool", &[]),
                    Type::Count => ("count", &[]),
                    Type::Int => ("int", &[]),
                    Type::Real => ("real", &[]),
                    Type::Node => ("node", &[]),
                    Type::Nodes => ("nodes", &[]),
                    Type::Choice(choices) => ("choice", choices),
                    Type::Property => ("property", &[]),
                };
                let end = |x: f64| serde_json::Number::from_f64(x).map_or(Json::Null, Json::Number);
                json!({
                    "name": p.name,
                    "type": ty,
                    "choices": choices,
                    "column": p.column,
                    "required": p.default.is_none(),
                    "default": p.default.map_or(Json::Null, |d| match d {
                        Literal::Unset => Json::Null,
                        Literal::Bool(b) => json!(b),
                        Literal::Count(x) => json!(x),
                        Literal::Int(x) => json!(x),
                        Literal::Real(x) => end(x),
                        Literal::Choice(c) => json!(c),
                    }),
                    "doc": p.doc,
                    "range": match p.range {
                        Some(Range::Whole(a, b)) => json!([a, b]),
                        Some(Range::Real(a, b)) => json!([end(a), end(b)]),
                        None => Json::Null,
                    },
                    "range_text": p.range.map(|r| r.to_string()),
                })
            })
            .collect();
        let pairs = |items: &mut dyn Iterator<Item = (&str, &str)>| -> Vec<Json> {
            items.map(|(name, doc)| json!([name, doc])).collect()
        };
        json!({
            "name": entry.name,
            "doc": entry.doc,
            "domain": self.domain.name(),
            "params": params,
            "rows": entry.rows,
            "first": [self.first.name(), self.first.column()],
            "query": entry.is_query(),
            "kept": self.kept,
            "flags": self
                .flags
                .iter()
                .map(|(flag, listed)| json!([flag, listed.to_json()]))
                .collect::<Vec<_>>(),
            "columns": pairs(&mut self.undirected.iter().map(|c| (c.name, c.doc))),
            "directed_columns": pairs(&mut self.directed.iter().map(|c| (c.name, c.doc))),
            "words": (self.words.iter())
                .map(|word| json!([word.name, word.of(WEIGHT_COLUMN)]))
                .collect::<Vec<_>>(),
            "facts": pairs(&mut self.facts.iter().map(|f| (f.name, f.doc))),
        })
    }
}

/// Every operation, by category, and every query, as the command line and Python derive their
/// forms from it.
#[must_use]
pub fn listing() -> Vec<Listed> {
    let mut all = operations();
    all.extend(queries());
    list(all)
}

/// `entries`, as [`listing`] lists them: one item per name.
///
/// # Panics
///
/// When an entry does not take a value of each type and range for a parameter without a
/// default: a defect of the entry, which its tests find.
#[must_use]
pub fn list(mut entries: Vec<&'static Entry>) -> Vec<Listed> {
    entries.sort_by_key(|e| e.category);
    entries
        .iter()
        .filter(|e| e.flag.is_none())
        .map(|&entry| {
            let flags = entries
                .iter()
                .filter(|e| e.name == entry.name)
                .filter_map(|e| Some((e.flag?, listed(e, Vec::new()))))
                .collect();
            listed(entry, flags)
        })
        .collect()
}

/// How the interfaces name the weight column of no graph in particular.
pub const WEIGHT_COLUMN: &str = "the weight column";

/// `entry` as [`list`] lists it, with `flags`.
fn listed(entry: &'static Entry, flags: Vec<(&'static str, Listed)>) -> Listed {
    // A parameter without a default takes any value of its type: the columns do not
    // depend on it. One that takes a column of the edges has one, whatever its name, so
    // that the columns are all that a call can have.
    let given = entry.params.iter().filter_map(|p| {
        let value = match p.default {
            _ if p.column => Value::Text(String::new()),
            Some(_) => return None,
            None => placeholder(p.ty, p.range),
        };
        Some((p.name, value))
    });
    let call = entry
        .call(given)
        .unwrap_or_else(|e| panic!("{}: {e}", entry.name));
    let schema = |directed| {
        call.result(Shape {
            directed,
            in_lists: directed,
            repeats: true,
            weight: true,
            time: true,
        })
    };
    let undirected = schema(false);
    Listed {
        entry,
        flags,
        undirected: undirected.columns,
        directed: schema(true).columns,
        domain: undirected.domain,
        first: undirected.first,
        kept: [false, true].map(|directed| schema(directed).stored),
        facts: undirected.facts,
        words: undirected.words,
    }
}

fn placeholder(ty: Type, range: Option<Range>) -> Value {
    let least = match range {
        Some(Range::Whole(a, _)) => a,
        _ => 0,
    };
    match ty {
        Type::Bool => Value::Bool(false),
        Type::Count => Value::Count(u32::try_from(least.max(0)).unwrap_or(u32::MAX)),
        Type::Int => Value::Int(least),
        Type::Real => Value::Real(match range {
            Some(Range::Real(a, _)) if a.is_finite() => a,
            _ => 0.0,
        }),
        Type::Node => Value::Node(0),
        Type::Nodes => Value::Nodes(
            NodeList::new([], &Memory::unlimited()).expect("no bytes are never refused"),
        ),
        Type::Choice(choices) => Value::Choice(choices.first().copied().unwrap_or("")),
        Type::Property => Value::Text(String::new()),
    }
}
