// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What a plan reads in a graph file besides its adjacencies: the columns that weigh a
//! pair ([`crate::weights`]), and counts of the graph that the build cannot make, from the
//! results its file keeps: the nodes of the largest component, and the levels of a
//! breadth-first search. A result
//! gives one only when the file would serve it, by the rule of `run::stored`: the call
//! its record names, rebuilt from the record, has the key the result is stored under,
//! and the file finds the result under that key (this graph, the current version, no
//! changed input, a row per node). A count that no such result gives is unknown, never
//! 0 and never guessed.

use everygraph_core::ByteSource;
use everygraph_format::container::{
    Container, ContainerError, FACTS, Form, GraphIdentity, Provenance,
};
use everygraph_kernels::operation::{Call, Shape, Type, Value};
use everygraph_kernels::result::Domain;

use crate::run;
use crate::weights::PairColumn;

/// A count of the graph, and the kept result it came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hint {
    /// The count.
    pub value: u64,
    /// The result, `results/<operation>/<key>`.
    pub from: String,
}

/// The columns that weigh a pair, and the counts of a graph that its kept results give;
/// `None` where none gives one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Hints {
    /// The columns of the file with a number per pair. A call that weighs a pair is planned
    /// with them: a plan without them has no column to name, and does not run on a graph
    /// whose rows are summed.
    pub pairs: Vec<PairColumn>,
    /// The nodes of the largest (weak) component: `largest` of a `components()` result.
    pub largest_component: Option<Hint>,
    /// The levels of a breadth-first search, the most seen: its `hops`, and one. A
    /// search cut by `max_hops` gives none.
    pub levels: Option<Hint>,
}

impl Hints {
    /// The columns of `file` that weigh a pair, and the counts that its kept results give,
    /// a graph of `nodes` nodes that is `directed` or not. Reads the layout and the
    /// statistics of each column of the pairs, the record of each result, those of the
    /// columns it read, and the layout of its first column, not the values.
    ///
    /// # Errors
    ///
    /// [`ContainerError::Read`] when the source fails.
    pub fn of<S: ByteSource>(
        file: &Container<S>,
        directed: bool,
        nodes: u32,
    ) -> Result<Self, ContainerError> {
        let mut hints = Self {
            pairs: PairColumn::of(file)?,
            ..Self::default()
        };
        let Ok(graph) = file.graph_identity() else {
            return Ok(hints);
        };
        for listed in file.results()? {
            if listed.form != Form::Columns || !listed.of_this_graph {
                continue;
            }
            let p = &listed.provenance;
            let Some(call) = recorded_call(p) else {
                continue;
            };
            let fact = |name: &str| {
                p.parameters
                    .get(&format!("{FACTS}{name}"))?
                    .parse::<u64>()
                    .ok()
            };
            let entry = call.entry();
            let (slot, value) = match (entry.name, entry.flag) {
                ("components", None) => (&mut hints.largest_component, fact("largest")),
                ("bfs", None) if !p.parameters.contains_key("max_hops") => {
                    (&mut hints.levels, fact("hops").map(|h| h + 1))
                }
                _ => continue,
            };
            let Some(value) = value else { continue };
            if slot.as_ref().is_some_and(|h| h.value >= value)
                || !served(file, &call, &listed.name, (graph, directed), nodes)?
            {
                continue;
            }
            *slot = Some(Hint {
                value,
                from: listed.name,
            });
        }
        Ok(hints)
    }
}

/// The call that `record` names: its entry, with each parameter of its key read back by
/// its type, and the default of each it leaves out. `None` when a value does not read
/// back (a list of nodes, which a key holds as a digest; a column named in place of a
/// choice) or the call is not valid.
fn recorded_call(record: &Provenance) -> Option<Call> {
    let parameters = record
        .parameters
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()));
    let entry = crate::operation(&record.operation, parameters)?;
    let mut given = Vec::new();
    for param in entry.params {
        let Some(text) = record.parameters.get(param.name) else {
            continue;
        };
        let value = match param.ty {
            Type::Bool => Value::Bool(text.parse().ok()?),
            Type::Count => Value::Count(text.parse().ok()?),
            Type::Int => Value::Int(text.parse().ok()?),
            Type::Real => Value::Real(text.parse().ok()?),
            Type::Node => Value::Node(text.parse().ok()?),
            Type::Choice(choices) => Value::Choice(choices.iter().find(|c| **c == text)?),
            Type::Property => Value::Text(text.clone()),
            Type::Nodes => return None,
        };
        given.push((param.name, value));
    }
    entry.call(given).ok()
}

/// Whether `file` serves the result `name` for `call`, as `run::stored` finds a result:
/// `name` is the section of the call's key, the file finds it under that key, and a
/// result of one row per node has `nodes` rows. A result that breaks its layout is not
/// served.
fn served<S: ByteSource>(
    file: &Container<S>,
    call: &Call,
    name: &str,
    (graph, directed): (GraphIdentity, bool),
    nodes: u32,
) -> Result<bool, ContainerError> {
    let found = run::key(call, graph, directed).and_then(|key| {
        if key.section_name()? != name {
            return Ok(None);
        }
        let Some(found) = file.find_columns(&key)? else {
            return Ok(None);
        };
        let schema = call.result(Shape {
            directed,
            in_lists: false,
        });
        match (schema.domain, schema.columns.first()) {
            (Domain::Nodes, Some(first)) => Ok(Some(
                found.column(first.name)?.layout().rows() == u64::from(nodes),
            )),
            _ => Ok(Some(true)),
        }
    });
    match found {
        Ok(served) => Ok(served == Some(true)),
        Err(e @ ContainerError::Read(_)) => Err(e),
        Err(_) => Ok(false),
    }
}
