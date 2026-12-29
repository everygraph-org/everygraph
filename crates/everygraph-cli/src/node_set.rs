// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A set of nodes in a file (`--personalize FILE`): one identifier on each line, or a CSV
//! or TSV table with a column `node`, such as `--out` writes.

use std::fs::File;
use std::io::{self, BufReader, Read};
use std::ops::Range;
use std::path::Path;

use everygraph_core::{ByteSource, Memory, MemoryError};
use everygraph_host::message;
use everygraph_host::table::Nodes;
use everygraph_ingest::ids::Key;
use everygraph_ingest::text::{ProblemKind, fields, record_end};
use everygraph_kernels::operation::{NodeList, NodeSetBuilder};

use crate::failure::{self, Failure};
use crate::graph;
use crate::machine::Limits;
use crate::render::counted;

/// The column of a table that names its nodes.
const COLUMN: &[u8] = b"node";

/// The longest line, or row of a table, in bytes: a file with a longer one is no set of
/// nodes, and is not read into memory to say so.
const LONGEST: usize = 1 << 16;

/// The bytes of a file that are held at once. With an identifier of it, twice while its list
/// grows, they are a holder of a fixed size below 1 MiB, in the process's part of the reserve
/// (ADR 0035, decision 1).
const HELD: usize = 4 * LONGEST;

/// The most bytes that [`read`] takes for the file at `path`, on a graph of `nodes` nodes, and
/// what the nodes that it gives then hold.
pub(crate) fn bytes(path: &Path, nodes: u32) -> (u64, u64) {
    // A node takes a byte and the end of its line, but for the one with an empty name. What is
    // not a regular file does not say how long it is.
    let file = path.metadata().ok().filter(std::fs::Metadata::is_file);
    let given = file.and_then(|file| u32::try_from(file.len() / 2 + 2).ok());
    NodeSetBuilder::bytes(nodes, given.unwrap_or(nodes))
}

/// The nodes that the file at `path` names, each by its number in the graph of `nodes`, the
/// file at `graph_at`, held under `memory` within `limits`, which hold [`bytes`].
///
/// # Errors
///
/// `UnknownNode` when one is not in the graph, with their number; `InvalidInput` when the
/// file names none or is no such file; `IoError`; `InsufficientBudget`.
pub(crate) fn read<S: ByteSource>(
    path: &Path,
    nodes: &Nodes<'_, S>,
    graph_at: &Path,
    (memory, limits): (&Memory, Limits),
) -> Result<NodeList, Failure> {
    let refused = |e: MemoryError| graph::past_opening(limits, e);
    let mut lines = Lines::open(path)?;
    let mut set = NodeSetBuilder::new(nodes.dictionary().len(), memory).map_err(refused)?;
    let find = |name: &[u8]| {
        let found = nodes.dictionary().lookup(Key::from(name));
        found.map_err(|e| graph::unread(graph_at, limits, e))
    };
    let (file, graph) = (path.display().to_string(), graph_at.display().to_string());
    // The first unknown identifier, what it is by the other rule, its line, and how many there are.
    let mut unknown: Option<(String, Option<message::OtherName>, u64, u64)> = None;
    // The first that is one node with its escapes turned back and another as it is written, and
    // whether each backslash is of an escape.
    let mut two: Option<(String, message::OtherName, u64)> = None;
    let mut all_escapes = true;
    let mut given = 0;
    while let Some(Given {
        line,
        name,
        escaped,
        is_whole,
    }) = lines.next()?
    {
        given += 1;
        all_escapes &= is_whole;
        let text = |name: &[u8]| String::from_utf8_lossy(name).into_owned();
        let other = |other: &Escaped| message::OtherName {
            name: text(&other.name),
            is_as_written: other.is_as_written,
        };
        match (find(name)?, &mut unknown) {
            (Some(id), _) => {
                if let Some(escaped) = escaped.filter(|_| two.is_none())
                    && find(&escaped.name)?.is_some()
                {
                    two = Some((text(name), other(escaped), line));
                }
                set.insert(id.get());
            }
            (None, Some((_, _, _, more))) => *more += 1,
            (None, unknown) => {
                *unknown = Some((text(name), escaped.map(other), line, 1));
            }
        }
    }
    let is_clear = (lines.table).is_none_or(|table| all_escapes == table.turns_back());
    drop(lines);
    if let Some((name, other, line)) = two.filter(|_| !is_clear) {
        let message = message::two_names_in_file(&name, &other, (&file, line), &graph);
        return Err((Failure::of_class(message).about(path)).on_existing_file());
    }
    if let Some((first, other, line, unknown)) = unknown {
        let first = (&*first, other.as_ref());
        let message = message::unknown_in_file(first, (&file, line), &graph, (unknown, given));
        return Err((Failure::of_class(message).about(path)).on_existing_file());
    }
    if given == 0 {
        return Err(invalid(path, "it names no node"));
    }
    set.finish().map_err(refused)
}

/// The Python expression for the identifiers in the file at `path`, numbers when `integers`,
/// and the module that it needs.
pub(crate) fn python(path: &Path, integers: bool) -> (String, Option<&'static str>) {
    let file = serde_json::json!(path.display().to_string());
    let of = |name: &str| {
        if integers {
            format!("int({name})")
        } else {
            name.to_owned()
        }
    };
    // A mark of the byte order at the start is no part of the first word.
    let open = |how: &str| format!("open({file}, encoding=\"utf-8-sig\"{how})");
    let table = Lines::open(path).ok().and_then(|lines| lines.table);
    let Some(table) = table else {
        let lines = format!("{}.read().split(\"\\n\")", open(""));
        return (
            format!("[{} for line in {lines} if line]", of("line")),
            None,
        );
    };
    // Where a row is one identifier, a comma in it separates nothing.
    let tabs = if table.separator == b'\t' || table.columns == 1 {
        ", delimiter=\"\\t\""
    } else {
        ""
    };
    let rows = format!("csv.DictReader({}{tabs})", open(", newline=\"\""));
    if table.turns_back() && !integers && has_escapes(path) {
        let node = r#"re.sub(r"\\([\\tnr])", lambda m: dict(t="\t", n="\n", r="\r").get(m[1], "\\"), row["node"])"#;
        return (format!("[{node} for row in {rows}]"), Some("csv, re"));
    }
    let nodes = format!("[{} for row in {rows}]", of("row[\"node\"]"));
    (nodes, Some("csv"))
}

/// Whether the file at `path` has a backslash; not when it cannot be read.
fn has_escapes(path: &Path) -> bool {
    let has = |file: File| -> io::Result<bool> {
        for byte in BufReader::new(file).bytes() {
            if byte? == b'\\' {
                return Ok(true);
            }
        }
        Ok(false)
    };
    File::open(path).and_then(has).unwrap_or(false)
}

/// A file that names no set of nodes, for `reason`.
fn invalid(path: &Path, reason: &str) -> Failure {
    let headline = format!("Cannot read {}: {reason}.", path.display());
    Failure::new("InvalidInput", headline, failure::INVALID)
        .about(path)
        .key("reason", reason)
        .ways(vec![(
            "give one identifier on each line, or a CSV or TSV table with a column node".into(),
            String::new(),
        )])
        .on_existing_file()
}

/// How the rows of a table are read.
#[derive(Clone, Copy)]
struct Table {
    /// What separates the fields of a row.
    separator: u8,
    /// The place of the column `node`.
    at: usize,
    /// The columns of the header.
    columns: usize,
}

impl Table {
    /// The table whose header is the first record of the text, if that has a column `node`; the
    /// text goes to the end of the file or not.
    fn of(text: (&[u8], bool), separator: u8) -> Option<Self> {
        let header = without_end(&text.0[..end(text, Some(separator))?]);
        let (mut at, mut columns) = (None, 0);
        let read = fields(header, separator, |name| {
            if *name == *COLUMN {
                at.get_or_insert(columns);
            }
            columns += 1;
        });
        read.ok()?;
        Some(Self {
            separator,
            at: at?,
            columns,
        })
    }

    /// The identifier of the row `line`, and how many fields the row has.
    fn node(self, line: &[u8]) -> Result<(Vec<u8>, usize), ProblemKind> {
        let (mut node, mut count) = (Vec::new(), 0);
        let read = fields(line, self.separator, |field| {
            if count == self.at {
                node = field.into_owned();
            }
            count += 1;
        });
        // The row of one column is its identifier, as it is unless it is a field in quotes.
        if self.columns == 1 {
            if read.is_err() || count > 1 || !line.starts_with(b"\"") {
                (node, count) = (line.to_vec(), 1);
            }
            return Ok((node, count));
        }
        read?;
        Ok((node, count))
    }

    /// Whether the escapes of its identifiers are turned back: it has the form that a pipe gets.
    /// That is not clear where a backslash is of no escape, for a pipe writes none. A single
    /// column is as it is written, and that is clear only then: it may be the first column of
    /// what a pipe got, which `cut` leaves.
    fn turns_back(self) -> bool {
        self.columns > 1 && self.separator == b'\t'
    }
}

/// What an identifier with escapes is by the rule that its table is not read by.
struct Escaped {
    name: Vec<u8>,
    /// Whether that is as it is written; else with its escapes turned back.
    is_as_written: bool,
}

/// `name` with what a piped table writes for a tab, a line end and a backslash turned back
/// (`table::escape`): `\t`, `\n`, `\r` and `\\`. Any other backslash is one, and then a piped
/// table did not write the name: `false`.
fn unescaped(name: &[u8]) -> (Vec<u8>, bool) {
    let (mut turned, mut from, mut is_whole) = (Vec::with_capacity(name.len()), 0, true);
    while from < name.len() {
        let escaped = match name.get(from..from + 2) {
            Some(b"\\t") => Some(b'\t'),
            Some(b"\\n") => Some(b'\n'),
            Some(b"\\r") => Some(b'\r'),
            Some(b"\\\\") => Some(b'\\'),
            _ => None,
        };
        is_whole &= escaped.is_some() || name[from] != b'\\';
        turned.push(escaped.unwrap_or(name[from]));
        from += if escaped.is_some() { 2 } else { 1 };
    }
    (turned, is_whole)
}

/// An identifier of a file.
struct Given<'a> {
    /// The line where its row starts.
    line: u64,
    name: &'a [u8],
    escaped: Option<&'a Escaped>,
    /// Whether each backslash of it is of an escape.
    is_whole: bool,
}

/// The identifiers of a file, in its order.
struct Lines<'p> {
    path: &'p Path,
    file: File,
    /// What is held of the file, of which the bytes before `at` were read.
    text: Vec<u8>,
    at: usize,
    /// Whether the file is held to its end.
    whole: bool,
    /// Lines read.
    line: u64,
    table: Option<Table>,
    name: Vec<u8>,
    escaped: Option<Escaped>,
}

impl<'p> Lines<'p> {
    /// The file at `path`, the header of a table read.
    fn open(path: &'p Path) -> Result<Self, Failure> {
        const COMPRESSED: [&[u8]; 2] = [b"\x1F\x8B", b"\x28\xB5\x2F\xFD"];
        let cannot = |e: io::Error| failure::io("read", path, &e).on_existing_file();
        everygraph_host::no_file(path).map_err(cannot)?;
        let mut lines = Self {
            path,
            file: File::open(path).map_err(cannot)?,
            text: Vec::with_capacity(HELD),
            at: 0,
            whole: false,
            line: 0,
            table: None,
            name: Vec::new(),
            escaped: None,
        };
        lines.fill()?;
        let start = lines.text.as_slice();
        if start.contains(&0) || COMPRESSED.iter().any(|magic| start.starts_with(magic)) {
            return Err(invalid(path, "it is not a text file"));
        }
        if start.starts_with(b"\xEF\xBB\xBF") {
            lines.at = 3;
        }
        let empty = lines.text[lines.at..]
            .iter()
            .take_while(|&&b| b == b'\n' || b == b'\r');
        let header = lines.at + empty.count();
        let held = (&lines.text[header..], lines.whole);
        lines.table = b",\t"
            .iter()
            .find_map(|&separator| Table::of(held, separator));
        if let Some(table) = lines.table {
            lines.record(Some(table.separator))?;
        }
        Ok(lines)
    }

    /// The next identifier; `None` at the end.
    fn next(&mut self) -> Result<Option<Given<'_>>, Failure> {
        let Some((line, row)) = self.record(self.table.map(|table| table.separator))? else {
            return Ok(None);
        };
        let row = &self.text[row];
        let Some(table) = self.table else {
            return Ok(Some(Given {
                line,
                name: row,
                escaped: None,
                is_whole: true,
            }));
        };
        let refused = |why: String| Err(invalid(self.path, &format!("line {line} {why}")));
        let (node, count) = match table.node(row) {
            Ok(read) => read,
            Err(ProblemKind::UnclosedQuote) => {
                return refused("opens quotes that are not closed within 64 KiB".to_owned());
            }
            Err(_) => return refused("has text after a closing quote".to_owned()),
        };
        if count != table.columns {
            let fields = counted(count as u64, "field", "fields");
            return refused(format!(
                "has {fields}, and the header has {}",
                table.columns
            ));
        }
        if node.is_empty() {
            return refused("has no node".to_owned());
        }
        let is_as_written = table.turns_back();
        let (turned, is_whole) = match is_as_written || table.columns == 1 {
            true => unescaped(&node),
            false => (node.clone(), true),
        };
        let (name, other) = match is_as_written {
            true => (turned, node),
            false => (node, turned),
        };
        let escaped = (name != other).then_some(Escaped {
            name: other,
            is_as_written,
        });
        (self.name, self.escaped) = (name, escaped);
        Ok(Some(Given {
            line,
            name: &self.name,
            escaped: self.escaped.as_ref(),
            is_whole,
        }))
    }

    /// The next record that is not empty, its fields separated by `separator`, or the next line
    /// without one: the line where it starts, and where it is in `text` without its end. `None`
    /// at the end.
    fn record(&mut self, separator: Option<u8>) -> Result<Option<(u64, Range<usize>)>, Failure> {
        loop {
            if !self.whole && self.text.len() - self.at <= LONGEST + 1 {
                self.fill()?;
            }
            let rest = &self.text[self.at..];
            if rest.is_empty() {
                return Ok(None);
            }
            let line = self.line + 1;
            let Some(len) = end((rest, self.whole), separator) else {
                let why = format!("line {line} is longer than 64 KiB");
                return Err(invalid(self.path, &why));
            };
            let text = without_end(&rest[..len]).len();
            let row = self.at..self.at + text;
            self.at += len;
            self.line += 1 + self.text[row.clone()]
                .iter()
                .filter(|&&b| b == b'\n')
                .count() as u64;
            if !row.is_empty() {
                return Ok(Some((line, row)));
            }
        }
    }

    /// Reads on from the file until as much of it is held as there is room for.
    fn fill(&mut self) -> Result<(), Failure> {
        self.text.drain(..std::mem::take(&mut self.at));
        let room = HELD - self.text.len();
        let read = (&mut self.file)
            .take(room as u64)
            .read_to_end(&mut self.text)
            .map_err(|e| failure::io("read", self.path, &e).on_existing_file())?;
        self.whole = read < room;
        Ok(())
    }
}

/// Where the record at the start of the text ends, as [`Lines::record`] reads it; the text goes
/// to the end of the file or not. `None` when it is longer than the longest.
fn end((text, whole): (&[u8], bool), separator: Option<u8>) -> Option<usize> {
    match separator {
        Some(separator) => record_end(text, separator, LONGEST, whole),
        None => {
            let longest = &text[..text.len().min(LONGEST + 1)];
            let line = longest.iter().position(|&b| b == b'\n').map(|k| k + 1);
            line.or_else(|| (whole && text.len() <= LONGEST).then_some(text.len()))
        }
    }
}

/// A record without its line end.
fn without_end(record: &[u8]) -> &[u8] {
    let line = record.strip_suffix(b"\n").unwrap_or(record);
    line.strip_suffix(b"\r").unwrap_or(line)
}

#[cfg(test)]
mod tests {
    use super::python;
    use crate::table::tests::Scratch;

    /// The Python of a file reads what the command reads: a table by its column `node`, whose
    /// rows are whole where it has no other, without the mark of the byte order, and else
    /// each line; as numbers where the graph has numbers.
    #[test]
    fn the_python_of_a_file_reads_it_as_the_command() {
        let dir = Scratch::new("node-set-python");
        let of = |text: &str, integers| {
            let path = dir.join("s.txt");
            std::fs::write(&path, text).unwrap();
            let file = serde_json::json!(path.display().to_string()).to_string();
            let (python, module) = python(&path, integers);
            (python.replace(&file, "FILE"), module)
        };
        for (text, integers, expected, module) in [
            (
                "a\nb\n",
                false,
                r#"[line for line in open(FILE, encoding="utf-8-sig").read().split("\n") if line]"#,
                None,
            ),
            (
                "\u{feff}score,node\n1,2\n",
                true,
                r#"[int(row["node"]) for row in csv.DictReader(open(FILE, encoding="utf-8-sig", newline=""))]"#,
                Some("csv"),
            ),
            (
                "node\nDoe, John\n",
                false,
                r#"[row["node"] for row in csv.DictReader(open(FILE, encoding="utf-8-sig", newline=""), delimiter="\t")]"#,
                Some("csv"),
            ),
            (
                "node\tscore\na\t1\n",
                false,
                r#"[row["node"] for row in csv.DictReader(open(FILE, encoding="utf-8-sig", newline=""), delimiter="\t")]"#,
                Some("csv"),
            ),
            (
                "node\tscore\nc\\\\d\t1\n",
                false,
                r#"[re.sub(r"\\([\\tnr])", lambda m: dict(t="\t", n="\n", r="\r").get(m[1], "\\"), row["node"]) for row in csv.DictReader(open(FILE, encoding="utf-8-sig", newline=""), delimiter="\t")]"#,
                Some("csv, re"),
            ),
        ] {
            assert_eq!(of(text, integers), (expected.to_owned(), module), "{text}");
        }
    }
}
