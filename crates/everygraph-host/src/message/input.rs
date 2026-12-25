// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The messages of files and inputs: an output in the way, a damaged graph file,
//! invalid rows and identifiers, columns, and a job that is busy.

use everygraph_ingest::text::LeadingZeros;
use serde_json::{Value, json};

use super::{Call, Message, Way};
use crate::render::Surface;
use crate::text::{count, counted};

/// A file in the way of an output (M-5): a graph file (`ours`), or another file.
#[must_use]
pub fn output_exists(path: &str, ours: bool, call: &Call) -> Message {
    let (holds, key, replace) = if ours {
        (
            "holds another graph",
            "other graph",
            "replace the other graph",
        )
    } else {
        (
            "was not written by Everygraph",
            "not ours",
            "replace the file",
        )
    };
    Message::new("OutputExists", format!("{path} exists and {holds}."))
        .key("path", path)
        .key("holds", key)
        .ways(vec![
            Way::new(
                "--out FILE",
                &call.with("out=\"FILE\""),
                "write the graph under another name",
            ),
            Way::new("--overwrite", &call.with("overwrite=True"), replace),
        ])
}

/// A graph file that is damaged, in `section` when that is known.
#[must_use]
pub fn corrupt(path: &str, what: &str, section: Option<&str>) -> Message {
    let verify = format!("everygraph verify {path}");
    Message::new("CorruptFile", format!("{path} is damaged: {what}."))
        .key("path", path)
        .key("section", section)
        .ways(vec![Way::new(&verify, &verify, "what is damaged")])
}

/// One invalid row of an input (§ 6.1).
#[derive(Clone, Debug)]
pub struct Problem {
    /// Its line, from 1.
    pub line: u64,
    /// What is wrong.
    pub problem: String,
    /// The column it is in, when one.
    pub column: Option<String>,
    /// The start of the line.
    pub excerpt: String,
}

/// The two forms of "run the same command again", after `what`.
fn again(what: &str) -> Way {
    Way::new(
        &format!("{what}, then run the same command again"),
        &format!("{what}, then run the same call again"),
        "",
    )
}

/// The way forward of identifiers that do not fit a column of integers; `call` is the read
/// in Python.
fn as_text(call: &Call) -> Way {
    Way::new(
        "--ids string",
        &call.with("ids=\"string\""),
        "read every identifier as text",
    )
}

/// An input with invalid rows (M-6): each problem at its line, how many there are and
/// how many lines were checked. Of the `invalid` rows, `zeros.rows` are refused for
/// identifiers that start with a zero, `zeros.identifiers` in all: where every row is one of these, the file
/// is right and its identifiers are text (U1 of `design/preview/first-use.md`). `call` is
/// the read in Python.
#[must_use]
pub fn invalid_rows(
    file: &str,
    problems: &[Problem],
    invalid: u64,
    lines: u64,
    zeros: LeadingZeros,
    call: &Call,
) -> Message {
    let document = |message: Message| {
        let problems: Vec<Value> = problems
            .iter()
            .map(|p| {
                json!({"file": file, "line": p.line, "problem": p.problem, "column": p.column,
                       "excerpt": p.excerpt})
            })
            .collect();
        message
            .key("problems", problems)
            .key("invalid_rows", invalid)
            .key("rows_checked", lines)
    };
    if zeros.rows == invalid {
        let mut why: Vec<String> = problems
            .iter()
            .map(|p| format!("{file}:{} {}", p.line, p.problem))
            .collect();
        why.push(format!(
            "{} in all.",
            counted(zeros.identifiers, "identifier", "identifiers")
        ));
        return document(misfits(file).why(why).ways(vec![as_text(call)]));
    }
    let mut why = Vec::new();
    for p in problems {
        why.push(format!("{file}:{:<12}{}", p.line, p.problem));
        why.push(format!("  {}", p.excerpt));
    }
    let shown = u64::try_from(problems.len()).unwrap_or(u64::MAX);
    if invalid > shown {
        why.push(format!("and {} more", count(invalid - shown)));
    }
    why.push(format!(
        "The whole file was checked: {}, {} of them invalid.",
        counted(lines, "line", "lines"),
        count(invalid)
    ));
    let (what, fix) = match invalid {
        1 => (
            "1 line is not a valid row".to_owned(),
            "correct that line".to_owned(),
        ),
        n => (
            format!("{n} lines are not valid rows"),
            format!("correct those {} lines", count(n)),
        ),
    };
    let mut ways = vec![again(&fix)];
    if zeros.rows > 0 {
        ways.push(as_text(call));
    }
    let message = Message::new("InvalidInput", format!("Cannot read {file}: {what}."));
    document(message.why(why).ways(ways))
}

/// The headline of identifiers of `file` that do not fit the kind of their column.
fn misfits(file: &str) -> Message {
    Message::new(
        "InvalidInput",
        format!("Cannot read {file}: some identifiers do not fit their column."),
    )
}

/// An input that changed while it was read.
#[must_use]
pub fn changed(file: &str) -> Message {
    Message::new("InvalidInput", format!("{file} changed while it was read.")).ways(vec![Way::new(
        "run the same command again once the file is complete",
        "run the same call again once the file is complete",
        "",
    )])
}

/// Identifiers that do not fit the kind of the others: the first `examples`, of
/// `count` in all; `call` is the read in Python.
#[must_use]
pub fn invalid_keys(file: &str, examples: &[String], count: u64, call: &Call) -> Message {
    let mut why: Vec<String> = examples
        .iter()
        .map(|k| format!("{k} does not fit the kind of the other identifiers"))
        .collect();
    why.push(format!(
        "{} in all.",
        counted(count, "identifier", "identifiers")
    ));
    misfits(file)
        .why(why)
        .key("column", "source and target")
        .key("invalid_rows", count)
        .ways(vec![as_text(call)])
}

/// A file that looks like an edge list and is not one, for `reason`: what `harm` reading
/// it as one would do, and what to `change` in it (U2 of `design/preview/first-use.md`).
fn other_format(file: &str, reason: &str, harm: &str, change: &str) -> Message {
    Message::new("InvalidInput", format!("Cannot read {file}: {reason}."))
        .why(vec![harm.to_owned()])
        .key("reason", reason)
        .ways(vec![Way::phrase(change, "")])
}

/// A Matrix Market file, for `reason`.
#[must_use]
pub fn matrix_market(file: &str, reason: &str) -> Message {
    other_format(
        file,
        reason,
        "Its line of sizes would be read as an edge.",
        "remove the lines that start with % and the line of sizes after them",
    )
}

/// A file whose first line declares two kinds of node, for `reason`.
#[must_use]
pub fn two_kinds(file: &str, reason: &str) -> Message {
    other_format(
        file,
        reason,
        "Both count from 1, so node 1 of one kind would be node 1 of the other.",
        "put a prefix on the identifiers of one column",
    )
}

/// Two stored columns of one name: a weight column named as one of the columns that
/// `--duplicates sum` stores, or one column read as the weight and the time.
#[must_use]
pub fn column_clash(file: &str, name: &str, call: &Call) -> Message {
    Message::new(
        "InvalidInput",
        format!("Cannot read {file}: two stored columns would be named {name}."),
    )
    .why(vec![
        "With --duplicates sum the graph stores edges, first and last; a weight column of \
         one of these names, or one column read as the weight and the time, would take the \
         same name."
            .to_owned(),
    ])
    .key("column", name)
    .ways(vec![
        Way::phrase("rename the column in the header", ""),
        Way::new(
            "--duplicates events",
            &call.with("duplicates=\"events\""),
            "keep each row as an event",
        ),
    ])
}

/// The result of an operation could not be kept in its graph file `file`, for `why`:
/// what the warning says, and what happens now, on `surface` (§ 6.2).
#[must_use]
pub fn unkept(surface: Surface, file: &str, why: &str) -> (String, &'static str) {
    match surface {
        Surface::Command => (
            format!("The result could not be kept in {file}."),
            "It is in the output, and is computed again next time.",
        ),
        Surface::Python => (
            format!("The result could not be kept in {file}: {why}."),
            "It is returned, and is computed again next time.",
        ),
    }
}

/// An identifier that is not a node of `graph`; with `of`, the number of the
/// identifiers given that are not, and of all given.
#[must_use]
pub fn unknown_node(node: &str, graph: &str, of: Option<(u64, u64)>) -> Message {
    let why = of
        .filter(|&(unknown, _)| unknown > 1)
        .map(|(unknown, given)| {
            format!(
                "{} of the {} given are not in it.",
                count(unknown),
                count(given)
            )
        });
    Message::new("UnknownNode", format!("{node} is not in {graph}."))
        .why(why.into_iter().collect())
        .key("node", node)
        .ways(vec![Way::phrase(
            "check the identifier: it is matched as the input wrote it",
            "",
        )])
}

/// A column the input does not have, or cannot have for `reason`; `header` lists the
/// columns its header has, when it has one (`design/DECISIONS.md`, "Python's words
/// where the contract gives none").
#[must_use]
pub fn unknown_column(file: &str, reason: &str, column: &str, header: Option<&str>) -> Message {
    Message::new("InvalidInput", format!("Cannot read {file}: {reason}."))
        .why(
            header
                .map(|h| format!("The header has: {h}."))
                .into_iter()
                .collect(),
        )
        .key("column", column)
        .ways(vec![match header {
            Some(_) => Way::phrase("name a column the header has", ""),
            None => Way::phrase("add a header line that names the columns", ""),
        }])
}

/// A column `column` beyond the `header` columns of the input's header, asked for by
/// position when no column was named.
#[must_use]
pub fn short_header(file: &str, reason: &str, column: &str) -> Message {
    Message::new("InvalidInput", format!("Cannot read {file}: {reason}."))
        .key("column", column)
        .ways(vec![
            Way::phrase("name the source and target columns the header has", ""),
            again("correct the file"),
        ])
}

/// A Parquet file given to a build on `surface`, which reads text edge lists only for
/// now.
#[must_use]
pub fn parquet(surface: Surface, file: &str) -> Message {
    let operation = match surface {
        Surface::Command => "ingest",
        Surface::Python => "eg.read",
    };
    let reason = "it is a Parquet file, and Parquet is not read yet: edges are read from \
                  text (CSV, TSV or whitespace; plain, .gz or .zst)";
    let ways = vec![Way::phrase(
        "write it as CSV with DuckDB or pandas, then read the CSV",
        "",
    )];
    super::unsupported(surface, operation, file, reason, ways)
}

/// An input that cannot be read for `reason`, which no other entry says.
#[must_use]
pub fn unreadable(file: &str, reason: &str) -> Message {
    Message::new("InvalidInput", format!("Cannot read {file}: {reason}."))
        .key("reason", reason)
        .ways(vec![again("correct the file")])
}

/// Another run of the same job holds its scratch directory.
#[must_use]
pub fn busy() -> Message {
    Message::new("EverygraphError", "Another run of this job is in progress.")
        .ways(vec![again("wait for it to end")])
}

/// An error of the engine that no other class describes.
#[must_use]
pub fn internal(what: &str) -> Message {
    Message::new("EverygraphError", what).ways(vec![Way::phrase(
        "report it at https://github.com/everygraph-org/everygraph/issues",
        "",
    )])
}
