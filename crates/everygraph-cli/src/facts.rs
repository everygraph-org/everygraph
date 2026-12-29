// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The facts of a result's run (`everygraph_kernels::result`) as a person reads them and
//! as the documents of `run` and `info` hold them (`docs/ux-contract.md` P-9).

use everygraph_engine::run::Table;
use everygraph_host::text::phrase;
use everygraph_kernels::result::Fact;
use serde_json::Value;

use crate::render::Style;

/// The facts of `table`'s summary, as a person reads them (§ 4.1).
pub(crate) fn facts_text(table: &Table, style: Style) -> String {
    table
        .facts()
        .filter(|(f, _)| f.summary)
        .filter_map(|(f, v)| phrase(f, v))
        .collect::<Vec<_>>()
        .join(style.dot())
}

pub(crate) fn fact_json(fact: Fact) -> Value {
    match fact {
        Fact::Count(n) => n.into(),
        Fact::Real(x) => serde_json::Number::from_f64(x).map_or(Value::Null, Value::Number),
        Fact::Bool(b) => b.into(),
    }
}

/// The facts of the summary, or `null` when there are none.
pub(crate) fn summary_json(table: &Table) -> Value {
    let summary: serde_json::Map<String, Value> = table
        .facts()
        .filter(|(f, _)| f.summary)
        .map(|(f, v)| (f.name.to_owned(), fact_json(v)))
        .collect();
    if summary.is_empty() {
        Value::Null
    } else {
        Value::Object(summary)
    }
}

#[cfg(test)]
mod tests {
    use everygraph_core::{Memory, NodeArray};
    use everygraph_engine::run::{Column, Table};
    use everygraph_kernels::operation::Shape;
    use everygraph_kernels::result::{Fact, Output};

    use crate::render::Style;

    /// The line above the table of `run communities` on a terminal says the count and
    /// the modularity it reached, as `docs/ux-contract.md` § 4.1 draws them, and not the
    /// iterations, which are not of the summary.
    #[test]
    fn the_summary_of_communities_says_its_modularity() {
        let call = everygraph_engine::call("communities", []).unwrap();
        let schema = call.result(Shape::default());
        let community = NodeArray::try_from_fn(&Memory::unlimited(), "t", 2, |_| 0).unwrap();
        let output = Output::column("community", Column::U32(community)).with_facts(vec![
            ("communities", Fact::Count(31_960)),
            ("modularity", Fact::Real(0.603_3)),
            ("iterations", Fact::Count(3)),
        ]);
        let table = Table::new(schema, output, 2).unwrap();
        let style = Style {
            unicode: true,
            colour: false,
            terminal: true,
            piped: false,
        };
        assert_eq!(
            super::facts_text(&table, style),
            "31,960 communities · modularity 0.603"
        );
    }
}
