// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The registry as the package reads it (`everygraph_engine::listing`): each operation's
//! name, doc line, parameters, flags, columns and facts, from which the package makes
//! its `Graph` methods; and a call of an operation from the values the package gives,
//! each read by its parameter's type.

use everygraph_engine::run::Call;
use everygraph_kernels::operation::{Param, Type, Value};
use pyo3::exceptions::{PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::PyDict;

use crate::table::NULL;

/// Every operation of the registry, in the order the help lists them, as one JSON array
/// of `everygraph_engine::Listed::to_json`, which the command line's `--json-usage`
/// holds too.
#[pyfunction]
pub(crate) fn operations() -> String {
    let all: Vec<_> = everygraph_engine::listing()
        .iter()
        .map(everygraph_engine::Listed::to_json)
        .collect();
    serde_json::Value::Array(all).to_string()
}

/// The call of the operation `name` with `params` by name, the others at their
/// defaults, on a graph whose weight column is `declared`. The parameter that selects the rows of the result takes `None` for a node
/// that is not in the graph.
///
/// # Errors
///
/// `ValueError` for a name or a parameter that no entry of the registry has, or a value
/// its parameter does not take; `TypeError` for a value not of its type.
pub(crate) fn call(
    name: &str,
    params: &Bound<'_, PyDict>,
    declared: Option<&str>,
) -> PyResult<Call> {
    let entries: Vec<_> = everygraph_engine::operations()
        .into_iter()
        .filter(|e| e.name == name)
        .collect();
    let mut given = Vec::with_capacity(params.len());
    for (key, value) in params {
        let key: String = key.extract()?;
        let param = (entries.iter().flat_map(|e| e.params)).find(|p| p.name == key);
        // A flag selects an entry of the name: it is a `bool`.
        let ty = param
            .map(|p| p.ty)
            .or_else(|| {
                entries
                    .iter()
                    .any(|e| e.flag == Some(&key))
                    .then_some(Type::Bool)
            })
            .ok_or_else(|| PyValueError::new_err(format!("{name} has no parameter {key}")))?;
        // The rows of a node that is not in the graph are null (`Table::take`).
        let value = if entries.iter().any(|e| e.rows == Some(key.as_str())) && !value.is_none() {
            let ids: Vec<Option<u32>> = value.extract()?;
            Value::Nodes(ids.into_iter().map(|id| id.unwrap_or(NULL)).collect())
        } else if let Some(p) = param.filter(|p| p.column) {
            weight(p, &value, declared)?
        } else {
            self::value(ty, &value)?
        };
        given.push((key, value));
    }
    everygraph_engine::call(name, given.iter().map(|(k, v)| (k.as_str(), v.clone())))
        .map_err(|e| PyValueError::new_err(everygraph_host::message::call_error(&e)))
}

/// The `weight` of `docs/api-sketch.md` § 2.4, as the parameter `p` takes it: `True`, the
/// default on a graph whose weight column is `declared`; `False`; or the name of a column.
fn weight(p: &Param, value: &Bound<'_, PyAny>, declared: Option<&str>) -> PyResult<Value> {
    if let Ok(named) = value.extract::<String>() {
        return Ok(Value::Text(named));
    }
    match value.extract::<bool>() {
        Ok(true) => Ok(p.weight_of(declared)),
        Ok(false) => Ok(Value::Choice("pairs")),
        Err(_) => Err(PyTypeError::new_err(format!(
            "{} must be True, False or the name of a weight column",
            p.name
        ))),
    }
}

/// `value` as a value of type `ty`; `None` is unset.
fn value(ty: Type, value: &Bound<'_, PyAny>) -> PyResult<Value> {
    if value.is_none() {
        return Ok(Value::Unset);
    }
    Ok(match ty {
        Type::Bool => Value::Bool(value.extract()?),
        Type::Count => Value::Count(value.extract()?),
        Type::Int => Value::Int(value.extract()?),
        Type::Real => Value::Real(value.extract()?),
        Type::Node => Value::Node(value.extract()?),
        Type::Nodes => Value::Nodes(value.extract()?),
        Type::Choice(choices) => {
            let chosen: String = value.extract()?;
            let found = choices.iter().find(|c| **c == chosen);
            Value::Choice(found.copied().ok_or_else(|| {
                PyValueError::new_err(format!("{chosen:?} is not one of {choices:?}"))
            })?)
        }
        Type::Property => Value::Text(value.extract()?),
    })
}
