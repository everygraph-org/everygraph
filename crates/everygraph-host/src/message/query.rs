// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What is said of the answer of a query: that it was cut short (`docs/ux-contract.md` § 6.2),
//! and that some of the nodes given are not in the graph.

use everygraph_kernels::operation::{Call, Cut, First, Reached, TIMEOUT, Truncated, Value as Arg};
use everygraph_kernels::result::{EdgeNames, Table};
use serde_json::{Value, json};

use super::Way;
use super::warning::Warning;
use crate::render::Surface;
use crate::text::{count, counted, printable};

/// The `timeout` of `op`, in seconds.
fn seconds(op: &Call) -> Option<f64> {
    match op.args().value(TIMEOUT) {
        Some(&Arg::Real(seconds)) => Some(seconds),
        _ => None,
    }
}

/// How the answer of `op` was cut short, as `truncated` in its document and its `meta`
/// (`docs/api-sketch.md` § 2.5).
#[must_use]
pub fn truncated(op: &Call, cut: &Truncated) -> Value {
    let mut document = json!({
        "by": match cut.by {
            Cut::Limit => "limit",
            Cut::Timeout => "timeout",
        },
        "limit": cut.limit,
        "rows": cut.rows,
        "where": cut.reached.map(|at| at.to_string()),
        "total": cut.total,
    });
    if cut.by == Cut::Timeout {
        document["timeout_seconds"] = json!(seconds(op));
    }
    document
}

/// The same in the footer of the table: `cut short at limit=10,000, in hop 2`.
#[must_use]
pub fn cut_at(op: &Call, cut: &Truncated) -> String {
    let at = match cut.by {
        Cut::Limit => format!("limit={}", count(cut.limit)),
        Cut::Timeout => format!("timeout={}", seconds(op).unwrap_or_default()),
    };
    let reached = match cut.reached {
        None => String::new(),
        Some(at @ Reached::Hop(_)) => format!(", in {at}"),
        Some(at @ Reached::Nodes { .. }) => format!(", for {at}"),
    };
    format!("cut short at {at}{reached}")
}

/// The warning that the answer `table` of `op` is `cut` short, with the rows that it has: the
/// first by the order that the operation declares, or by the column `by` that its caller ranks
/// it by. The columns have the `names` of the graph.
#[must_use]
pub fn cut_short(
    surface: Surface,
    (op, table, names): (&Call, &Table, &EdgeNames),
    cut: &Truncated,
    by: Option<First>,
) -> Warning {
    let schema = table.schema();
    let column = |by: First| {
        let spec = schema.columns.iter().find(|spec| spec.name == by.column());
        printable(spec.map_or(by.column(), |spec| names.name(schema, spec)))
    };
    let (one, many) = match cut.reached {
        Some(Reached::Hop(_)) => ("node", "nodes"),
        _ => ("row", "rows"),
    };
    let each = match cut.reached {
        Some(at @ Reached::Nodes { .. }) => format!(" for {at}"),
        _ => String::new(),
    };
    let headline = match cut.by {
        Cut::Limit => format!(
            "stopped at its limit of {}{each}",
            counted(cut.limit, one, many)
        ),
        Cut::Timeout => format!(
            "stopped at its timeout of {} s, with {}",
            seconds(op).unwrap_or_default(),
            counted(cut.rows, one, many)
        ),
    };
    let mut why = Vec::new();
    if let Some(at @ Reached::Hop(_)) = cut.reached {
        why.push(format!(
            "It was part of the way through {at}, so the result is partial."
        ));
    }
    if let Some(total) = cut.total {
        why.push(format!("There are {}.", count(total)));
    }
    match (schema.first, by) {
        (First::Order(_), Some(by)) => why.push(format!(
            "These are the first in the order of the graph, so a higher {} may be among the others.",
            column(by)
        )),
        (First::Order(_), None) if cut.by == Cut::Timeout => {
            why.push("Another run may stop at another row.".to_owned());
        }
        (First::Order(_), None) if cut.reached.is_none() => {
            why.push("These are the first in the order of the graph.".to_owned());
        }
        (First::Order(_), None) => {}
        (first, by) => {
            why.push(format!(
                "These are the highest by {}, a tie in the order of the graph.",
                column(by.unwrap_or(first))
            ));
        }
    }
    let further = match cut.by {
        // The number that is enough where the graph says it, else ten times the one before. That
        // of several nodes is for each.
        Cut::Limit => {
            let total = cut.total.filter(|_| cut.reached.is_none());
            let limit = total.unwrap_or(cut.limit.saturating_mul(10));
            Way::new(
                &format!("--limit {limit}"),
                &format!("limit={}", count(limit).replace(',', "_")),
                "",
            )
        }
        Cut::Timeout => {
            let more = 10.0 * seconds(op).unwrap_or_default();
            // A timeout of 0 is a search of nothing.
            let more = if more > 0.0 { more } else { 10.0 };
            Way::new(&format!("--timeout {more}"), &format!("timeout={more}"), "")
        }
    };
    let name = match surface {
        Surface::Command => op.name().replace('_', "-"),
        Surface::Python => op.name().to_owned(),
    };
    Warning {
        message: format!("cut short: {name} {headline}."),
        why: why.join(" "),
        heading: "To go further",
        ways: vec![further],
        ..Warning::default()
    }
}

/// The warning that `unknown` of the `given` nodes of a query are not in `graph`, `first` the
/// first of them.
#[must_use]
pub fn unknown_nodes(first: &str, graph: &str, (unknown, given): (u64, u64)) -> Warning {
    let (are, first) = match unknown {
        1 => ("is", format!(": {}", printable(first))),
        _ => ("are", format!(", the first {}", printable(first))),
    };
    let message = format!(
        "{} of the {} given {are} not in {}{first}.",
        count(unknown),
        counted(given, "node", "nodes"),
        printable(graph)
    );
    Warning {
        message,
        ..Warning::default()
    }
}
