// SPDX-License-Identifier: Apache-2.0 OR MIT

//! How a table was read where its file may say otherwise: what its first line was taken for, and
//! the direction. The summary of a read says it, and so does the graph for as long as it exists:
//! its record keeps it ([`Reading::recorded`]).

use std::collections::BTreeMap;

use everygraph_engine::weights::Total;
use everygraph_ingest::build::DirectedFrom;
use everygraph_ingest::text::Layout;
use serde_json::{Value, json};

use crate::build::Asked;
use crate::message::{Warning, Way, on_one_line};
use crate::render::Surface;
use crate::text::{WIDTH, cut, printable, value};

/// The parameters of a graph's record that keep it. They do not name the graph: the cache does
/// not compare them.
const HEADER: &str = "read.header";
const HEADER_FROM: &str = "read.header_from";
const DIRECTED: &str = "directed";
const DIRECTED_FROM: &str = "read.directed_from";
const IF_FIRST: &str = "read.if_first";
const IF_FIRST_IN_PYTHON: &str = "read.if_first.python";
const IF_LAST: &str = "read.if_last";
const IF_LAST_IN_PYTHON: &str = "read.if_last.python";

/// The most characters of a line that the record keeps.
const KEPT: usize = 160;

/// A line, and the one under it where the file did not say what the line does.
pub type Said = (String, Option<String>);

/// How a table was read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reading {
    /// The names of the header, or what the first row is; `None` for a table whose format has
    /// the names of its columns.
    first_line: Option<String>,
    /// How that is known ([`FirstLine::name`](everygraph_ingest::text::FirstLine::name)).
    header_from: String,
    has_header: bool,
    /// Where that is a guess, the options that take it for the other, as Python takes them and as the
    /// command does; `None` where that gives no graph.
    if_first: Option<(String, String)>,
    directed: bool,
    /// How that is known ([`DirectedFrom::name`]).
    directed_from: String,
    /// The comment that says it, while the file is read.
    comment: Option<&'static str>,
    /// Where the first column was taken for the numbers of the rows since the first line has one
    /// name fewer than each row has fields: the options of the table whose last column has no name,
    /// as Python takes them and as the command does.
    if_last: Option<(String, String)>,
}

impl Reading {
    /// The reading of a table of `layout`, `is_text` or Parquet, that was `asked` for, whose graph is
    /// `directed`.
    pub(crate) fn of(
        asked: &Asked,
        layout: &Layout,
        is_text: bool,
        directed: bool,
        from: DirectedFrom,
    ) -> Self {
        // One character past those that are kept says that there are more.
        let names = layout.header.as_ref().map(|names| {
            let shown = names.iter().map(|name| match name.trim() {
                "" => "(no name)",
                _ => name,
            });
            let joined = shown.flat_map(|name| [", ", name]).skip(1);
            joined.flat_map(str::chars).take(KEPT + 1).collect()
        });
        let first_line = names.or_else(|| layout.first_row.clone());
        Self {
            first_line: first_line
                .filter(|_| is_text)
                .map(|line| cut(&printable(&line), KEPT)),
            header_from: layout.first_line.name().to_owned(),
            has_header: layout.header.is_some(),
            if_first: (layout.if_first.as_ref()).map(|call| on_one_line(asked, call)),
            directed,
            directed_from: from.name().to_owned(),
            comment: match from {
                DirectedFrom::Comment(words) => Some(words),
                _ => None,
            },
            if_last: (layout.other.as_ref()).map(|other| on_one_line(asked, &other.call)),
        }
    }

    /// The reading that the record `parameters` of a graph keeps; `None` where it keeps none.
    #[must_use]
    pub fn recorded(parameters: &BTreeMap<String, String>) -> Option<Self> {
        let of = |key: &str| parameters.get(key).cloned();
        let is = |key: &str| of(key).is_some_and(|value| value == "true");
        Some(Self {
            first_line: of(HEADER),
            header_from: of(HEADER_FROM).unwrap_or_default(),
            has_header: is("header"),
            if_first: of(IF_FIRST_IN_PYTHON).zip(of(IF_FIRST)),
            directed: is(DIRECTED),
            directed_from: of(DIRECTED_FROM)?,
            comment: None,
            if_last: of(IF_LAST_IN_PYTHON).zip(of(IF_LAST)),
        })
    }

    /// Puts it in the record `parameters`, which has the graph's direction and whether the table
    /// has a header.
    pub(crate) fn record(&self, parameters: &mut BTreeMap<String, String>) {
        let header = self.first_line.clone().map(|line| (HEADER, line));
        let from = header.is_some().then(|| self.header_from.clone());
        let [first, last] = [&self.if_first, &self.if_last].map(|options| options.clone().unzip());
        let kept = [
            header,
            from.map(|from| (HEADER_FROM, from)),
            Some((DIRECTED_FROM, self.directed_from.clone())),
            first.0.map(|python| (IF_FIRST_IN_PYTHON, python)),
            first.1.map(|command| (IF_FIRST, command)),
            last.0.map(|python| (IF_LAST_IN_PYTHON, python)),
            last.1.map(|command| (IF_LAST, command)),
        ];
        parameters.extend(kept.into_iter().flatten().map(|(k, v)| (k.to_owned(), v)));
    }

    /// The lines of the label `header`: what the first line was taken for, within `width`
    /// characters, and where nothing said it, when it is the other and the options for that.
    #[must_use]
    pub fn header(&self, surface: Surface, width: usize) -> Option<Said> {
        let line = self.first_line.as_ref()?;
        let line = match self.has_header {
            true => cut(line, width),
            false => cut(&format!("none: the first row is {line}"), width),
        };
        let other = self.if_first.as_ref().map(|(python, command)| {
            let when = match self.has_header {
                true => "if this is a row",
                false => "if this names the columns",
            };
            let options = match surface {
                Surface::Python => python,
                Surface::Command => command,
            };
            format!("{when}: {options}")
        });
        Some((line, other))
    }

    /// The warning of a table that was read as the common one of two.
    #[must_use]
    pub fn warning(&self) -> Option<Warning> {
        let (python, command) = self.if_last.as_ref()?;
        Some(Warning {
            code: "row-numbers",
            message: "Column 1 was taken for row numbers: the first line has one name fewer."
                .to_owned(),
            ways: vec![Way::new(command, python, "if the last column has no name")],
            ..Warning::default()
        })
    }

    /// The direction, and what said it.
    fn direction_and(&self, more: &str) -> String {
        let directed = match self.directed {
            true => "directed",
            false => "undirected",
        };
        let from = match (&*self.directed_from, self.comment) {
            ("comment", Some(words)) => format!("from the comment {words}"),
            ("comment", None) => "from a comment in the file".to_owned(),
            ("column names", _) => "from the column names".to_owned(),
            ("default", _) => "nothing says a direction".to_owned(),
            _ => return directed.to_owned(),
        };
        format!("{directed} ({from}{more})")
    }

    /// The direction, what said it, and unless the caller did, the option for the other.
    #[must_use]
    pub fn direction(&self, surface: Surface) -> String {
        let option = direction_option(!self.directed, surface);
        self.direction_and(&format!("; to change: {option}"))
    }

    /// What a graph that was read before says of itself: [`header`](Self::header), and its
    /// direction with what said it, each with the option for the other where nothing did.
    #[must_use]
    pub fn of_a_graph(&self, surface: Surface, width: usize) -> (Option<Said>, Said) {
        let header = self.header(surface, width).map(|(line, other)| {
            let again = |other: String| other.replacen(": ", ": read it again with ", 1);
            (line, other.map(again))
        });
        let default = self.directed_from == DirectedFrom::Default.name();
        let other = default.then(|| {
            let option = direction_option(!self.directed, surface);
            format!("to change: read it again with {option}")
        });
        (header, (self.direction_and(""), other))
    }

    /// Its [`warning`](Self::warning), as a document has it.
    pub(crate) fn note(&self) -> Option<Value> {
        self.warning().map(|warning| warning.document())
    }

    /// Its part of the document of what was made.
    #[must_use]
    pub fn document(&self) -> Value {
        let line = self.first_line.as_ref();
        json!({
            "header": line.filter(|_| self.has_header),
            "first_row": line.filter(|_| !self.has_header),
            "header_from": line.map(|_| &self.header_from),
            "directed": self.directed,
            "directed_from": self.directed_from,
            "note": self.note(),
        })
    }
}

/// The lines that a graph in Python shows of how its table was read, by the record `parameters`
/// of the graph; its direction alone where the record keeps no more.
#[must_use]
pub fn graph_text(parameters: &BTreeMap<String, String>, directed: bool) -> String {
    let Some(reading) = Reading::recorded(parameters) else {
        let direction = if directed { "directed" } else { "undirected" };
        return format!("  edges     {direction}");
    };
    let (header, edges) = reading.of_a_graph(Surface::Python, WIDTH - LABEL);
    let line = |(label, (line, other)): (&str, Said)| {
        let other = other.map_or_else(String::new, |other| format!("\n{:LABEL$}{other}", ""));
        format!("  {label:<10}{line}{other}")
    };
    let lines = header.map(|header| ("header", header)).into_iter();
    let lines: Vec<String> = lines.chain([("edges", edges)]).map(line).collect();
    lines.join("\n")
}

/// The weights of a graph in figures, for the lines of what a read made: `weight amount: sum
/// 12,840,113.2, from 0.01 to 98,000`.
#[must_use]
pub fn weight_text(total: &Total) -> String {
    format!("weight {}", figures(total, ": "))
}

/// The name of the weights and their figures, `between` them.
#[must_use]
pub fn figures(total: &Total, between: &str) -> String {
    let (least, most) = total.range;
    let sum = total.sum.map(|sum| format!("sum {}, ", value(sum)));
    let name = cut(&printable(&total.name), 40);
    format!(
        "{name}{between}{}from {} to {}",
        sum.unwrap_or_default(),
        value(least),
        value(most)
    )
}

/// The same as a document has them.
#[must_use]
pub fn weight_document(total: &Total) -> Value {
    let (least, most) = total.range;
    json!({"name": total.name, "sum": total.sum, "min": least, "max": most})
}

/// The columns that a label takes before its line.
const LABEL: usize = 12;

/// The option that says whether the first line `is` a header.
pub(crate) fn header_option(is: bool, surface: Surface) -> &'static str {
    match (surface, is) {
        (Surface::Command, true) => "--header yes",
        (Surface::Command, false) => "--header no",
        (Surface::Python, true) => "header=True",
        (Surface::Python, false) => "header=False",
    }
}

/// The option that says whether the edges have a direction.
pub(crate) fn direction_option(directed: bool, surface: Surface) -> &'static str {
    match (surface, directed) {
        (Surface::Command, true) => "--directed",
        (Surface::Command, false) => "--undirected",
        (Surface::Python, true) => "directed=True",
        (Surface::Python, false) => "directed=False",
    }
}
