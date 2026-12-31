// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Nodes in a file (`--personalize FILE`, `--nodes-from FILE`): one identifier on each line, or a
//! CSV or TSV table with a column `node`, such as `--out` writes; `-` is the standard input. In a
//! graph with types of node, an identifier has its type before it (`film:1`) or in the column
//! `node_type`, where nodes of two types have it.

use std::fs::File;
use std::io::{self, BufReader, Read as _};
use std::ops::Range;
use std::path::Path;

use everygraph_core::{ByteSource, Memory, MemoryError, SegVec};
use everygraph_host::message;
use everygraph_host::table::Nodes;
use everygraph_host::text::python_string;
use everygraph_ingest::ids::{Dictionary, DictionaryError, Found, Key, shown};
use everygraph_ingest::text::{ProblemKind, fields, record_end};
use everygraph_kernels::operation::{Asked, NodeList, NodeSetBuilder};

use crate::failure::{self, Failure};
use crate::graph;
use crate::machine::Limits;
use crate::operations::Names;
use crate::render::counted;

/// The column of a table that names its nodes.
const COLUMN: &[u8] = b"node";
/// The column of a table that has their types.
const TYPES: &[u8] = b"node_type";

/// The longest line, or row of a table, in bytes: a file with a longer one is no set of
/// nodes, and is not read into memory to say so.
const LONGEST: usize = 1 << 16;

/// The bytes of a file that are held at once. With an identifier of it, twice while its list
/// grows, they are a holder of a fixed size below 1 MiB, in the process's part of the reserve
/// (ADR 0035, decision 1).
const HELD: usize = 4 * LONGEST;

/// What the nodes of a file are for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum As {
    /// A set, in which each is a node of the graph.
    Set,
    /// What a query asks about, in the order of the file: [`Asked::UNKNOWN`] stands for one that
    /// the graph does not have.
    Asked,
}

/// Which of the nodes given to a query are not in the graph.
#[derive(Clone, Debug, Default)]
pub(crate) struct Unknown {
    /// The first of them.
    pub(crate) first: String,
    /// How many there are.
    pub(crate) unknown: u64,
    /// The nodes given.
    pub(crate) given: u64,
}

impl Unknown {
    /// Counts one more node given, found as `id` or not; what stands for it in the list.
    pub(crate) fn count(&mut self, id: Option<u32>, text: impl FnOnce() -> String) -> u32 {
        self.given += 1;
        id.unwrap_or_else(|| {
            if self.unknown == 0 {
                self.first = text();
            }
            self.unknown += 1;
            Asked::UNKNOWN
        })
    }
}

/// The nodes of a file while it is read.
enum Read {
    Set(NodeSetBuilder),
    Asked(SegVec<u32>),
}

/// Whether `path` is the standard input.
fn is_standard_input(path: &Path) -> bool {
    path.as_os_str() == "-"
}

/// The most bytes that [`read`] takes for the file at `path`, on a graph of `nodes` nodes, and
/// what the nodes that it gives then hold. Those of a query that come from a pipe are counted as
/// they come.
pub(crate) fn bytes(path: &Path, nodes: u32, form: As) -> (u64, u64) {
    let given = lines(path);
    match form {
        As::Set => {
            let given = given.and_then(|given| u32::try_from(given).ok());
            NodeSetBuilder::bytes(nodes, given.unwrap_or(nodes))
        }
        As::Asked => {
            let list = 4 * given.unwrap_or(0) as u64;
            (list, list)
        }
    }
}

/// The lines of the file at `path`, each at most one node, by a pass over it; `None` for what is
/// not a regular file, which can be read once, or cannot be read.
fn lines(path: &Path) -> Option<usize> {
    let file = path.metadata().ok().filter(std::fs::Metadata::is_file);
    file.filter(|_| !is_standard_input(path))?;
    let mut file = File::open(path).ok()?;
    let (mut text, mut lines) = (vec![0; LONGEST], 1);
    loop {
        match file.read(&mut text).ok()? {
            0 => return Some(lines),
            read => lines += text[..read].iter().filter(|&&b| b == b'\n').count(),
        }
    }
}

/// The nodes that the file at `path` names, `form` for what, each by its number in the graph of
/// `nodes`, the file at `graph_at`, held under `memory` within `limits`, which hold [`bytes`];
/// `asked` counts those of a query.
///
/// # Errors
///
/// `UnknownNode` when one of a set is not in the graph, with their number; `InvalidInput` when the
/// file names none or is no such file; `IoError`; `InsufficientBudget`.
pub(crate) fn read<S: ByteSource>(
    path: &Path,
    nodes: &Nodes<'_, S>,
    graph_at: &Path,
    (memory, limits): (&Memory, Limits),
    (form, asked): (As, &mut Unknown),
) -> Result<NodeList, Failure> {
    let refused = |e: MemoryError| graph::past_opening(limits, e);
    let mut lines = Lines::open(path)?;
    let mut read = match form {
        As::Set => {
            let set = NodeSetBuilder::new(nodes.dictionary().len(), memory);
            Read::Set(set.map_err(refused)?)
        }
        As::Asked => {
            let mut ids = SegVec::new(memory, "the nodes given");
            let given = self::lines(path).unwrap_or(0);
            ids.try_reserve(given).map_err(refused)?;
            Read::Asked(ids)
        }
    };
    let find = |of_type: Option<&[u8]>, name: &[u8]| {
        let found = find(nodes.dictionary(), of_type, name);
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
    while let Some((line, node)) = lines.next()? {
        given += 1;
        let (of_type, name) = (node.of_type.as_deref(), &*node.name);
        all_escapes &= node.is_whole;
        let text = |name: &[u8]| {
            let name = shown(name);
            match of_type {
                Some(of_type) => format!("{}:{name}", shown(of_type)),
                None => name.into_owned(),
            }
        };
        let other = |other: &Escaped| message::OtherName {
            name: text(&other.name),
            is_as_written: other.is_as_written,
        };
        let found = find(of_type, name)?;
        if let (Read::Asked(ids), Found::Node(_) | Found::Unknown) = (&mut read, &found) {
            let id = match &found {
                Found::Node(id) => Some(id.get()),
                _ => None,
            };
            let id = asked.count(id, || text(name));
            ids.try_push(id).map_err(refused)?;
        }
        match (found, &mut unknown) {
            (Found::Unknown, _) if form == As::Asked => {}
            (Found::Node(id), _) => {
                if let Some(escaped) = node.escaped.as_ref().filter(|_| two.is_none())
                    && !matches!(find(of_type, &escaped.name)?, Found::Unknown)
                {
                    two = Some((text(name), other(escaped), line));
                }
                if let Read::Set(set) = &mut read {
                    set.insert(id.get());
                }
            }
            (Found::Several(types), _) => {
                let several = message::several_in_file(&text(name), (&file, line), &graph, &types);
                return Err(Failure::of(several, failure::USAGE).on_existing_file());
            }
            (Found::Unknown, Some((_, _, _, more))) => *more += 1,
            (Found::Unknown, unknown) => {
                *unknown = Some((text(name), node.escaped.as_ref().map(other), line, 1));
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
    match read {
        Read::Set(set) => set.finish().map_err(refused),
        Read::Asked(ids) => Ok(ids.into()),
    }
}

/// The nodes of `name`, a line or the cell of a row whose type is `of_type`. A graph without
/// types has nothing to compare the type with.
fn find<S: ByteSource>(
    dictionary: &Dictionary<'_, S>,
    of_type: Option<&[u8]>,
    name: &[u8],
) -> Result<Found, DictionaryError> {
    let Some(of_type) = of_type.filter(|_| dictionary.has_types()) else {
        return dictionary.find_text(name);
    };
    match std::str::from_utf8(of_type) {
        Ok(of_type) => dictionary.find_in(Some(of_type), Key::from(name)),
        Err(_) => Ok(Found::Unknown),
    }
}

/// The Python expression for the identifiers in the file at `path`, as `names` says of the
/// graph, and the module that it needs.
pub(crate) fn python(path: &Path, names: &Names) -> (String, Option<&'static str>) {
    if is_standard_input(path) {
        let lines = r#"[line for line in sys.stdin.read().split("\n") if line]"#;
        return (lines.to_owned(), Some("sys"));
    }
    let file = serde_json::json!(path.display().to_string());
    // The types of a graph: Python finds an integer in its text too.
    let types = names
        .types()
        .map(python_string)
        .collect::<Vec<_>>()
        .join(", ");
    let has_types = !types.is_empty();
    let integers = names.are_integers() && !has_types;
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
        if has_types {
            let node = format!("(a, c) if b and a in ({types}) else line");
            let parts = "for a, b, c in [line.partition(\":\")]";
            return (
                format!("[{node} for line in {lines} if line {parts}]"),
                None,
            );
        }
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
    let escaped = table.turns_back() && !integers && has_escapes(path);
    // As bytes, which Python takes for a node too: its name may not be UTF-8.
    let turned = |cell: &str| {
        let back = r#"dict(t=b"\t", n=b"\n", r=b"\r").get(m[1].decode(), bytes.fromhex(m[1][1:].decode()) or b"\\")"#;
        format!(
            r#"re.sub(rb"\\(x[89a-f][0-9a-f]|[\\tnr])", lambda m: {back}, row["{cell}"].encode())"#
        )
    };
    let node = match escaped {
        true => turned("node"),
        false => of("row[\"node\"]"),
    };
    let escaped_types = table.turns_back() && names.types().any(|name| name.contains('\\'));
    let of_type = match escaped_types {
        true => turned("node_type") + ".decode()",
        false => "row[\"node_type\"]".to_owned(),
    };
    let node = match has_types && table.types_at.is_some() {
        true => format!("({of_type}, {node})"),
        false => node,
    };
    let modules = if escaped || escaped_types {
        "csv, re"
    } else {
        "csv"
    };
    (format!("[{node} for row in {rows}]"), Some(modules))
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
    let name = match is_standard_input(path) {
        true => "the standard input".to_owned(),
        false => path.display().to_string(),
    };
    let headline = format!("Cannot read {name}: {reason}.");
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
    /// That of the column `node_type`.
    types_at: Option<usize>,
    /// The columns of the header.
    columns: usize,
}

impl Table {
    /// The table whose header is the first record of the text, if that has a column `node`; the
    /// text goes to the end of the file or not.
    fn of(text: (&[u8], bool), separator: u8) -> Option<Self> {
        let header = without_end(&text.0[..end(text, Some(separator))?]);
        let (mut at, mut types_at, mut columns) = (None, None, 0);
        let read = fields(header, separator, |name| {
            if *name == *COLUMN {
                at.get_or_insert(columns);
            } else if *name == *TYPES {
                types_at.get_or_insert(columns);
            }
            columns += 1;
        });
        read.ok()?;
        Some(Self {
            separator,
            at: at?,
            types_at,
            columns,
        })
    }

    /// The node of the row `line`, and how many fields the row has.
    fn node(self, line: &[u8]) -> Result<(Given, usize), ProblemKind> {
        let (mut of_type, mut name, mut count) = (None, Vec::new(), 0);
        let read = fields(line, self.separator, |field| {
            if count == self.at {
                name = field.into_owned();
            } else if self.types_at == Some(count) {
                of_type = Some(field.into_owned()).filter(|name| !name.is_empty());
            }
            count += 1;
        });
        // The row of one column is its identifier, as it is unless it is a field in quotes.
        if self.columns == 1 {
            if read.is_err() || count > 1 || !line.starts_with(b"\"") {
                (name, count) = (line.to_vec(), 1);
            }
        } else {
            read?;
        }
        let mut node = Given {
            of_type,
            name,
            escaped: None,
            is_whole: true,
        };
        let is_as_written = self.turns_back();
        if is_as_written || self.columns == 1 {
            let (mut other, is_whole) = unescaped(&node.name);
            node.is_whole = is_whole;
            if is_as_written {
                std::mem::swap(&mut node.name, &mut other);
                if let Some(of_type) = &mut node.of_type {
                    let (turned, is_whole) = unescaped(of_type);
                    *of_type = turned;
                    node.is_whole &= is_whole;
                }
            }
            node.escaped = (other != node.name).then_some(Escaped {
                name: other,
                is_as_written,
            });
        }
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

/// `name` with what a piped table writes for a tab, a line end, a backslash and a byte that is not
/// UTF-8 turned back ([`escaped`](everygraph_host::table::escaped)): `\t`, `\n`, `\r`, `\\` and
/// `\xff`. Any other backslash is one, and then a piped table did not write the name: `false`.
fn unescaped(name: &[u8]) -> (Vec<u8>, bool) {
    let digit = |c: u8| if c < b'a' { c - b'0' } else { c - b'a' + 10 };
    let (mut turned, mut from, mut is_whole) = (Vec::with_capacity(name.len()), 0, true);
    while from < name.len() {
        let (byte, length) = match name[from..] {
            [b'\\', b't', ..] => (b'\t', 2),
            [b'\\', b'n', ..] => (b'\n', 2),
            [b'\\', b'r', ..] => (b'\r', 2),
            [b'\\', b'\\', ..] => (b'\\', 2),
            // No byte below 0x80 is written so: it is UTF-8.
            [
                b'\\',
                b'x',
                high @ (b'8'..=b'9' | b'a'..=b'f'),
                low @ (b'0'..=b'9' | b'a'..=b'f'),
                ..,
            ] => (digit(high) << 4 | digit(low), 4),
            [byte, ..] => {
                is_whole &= byte != b'\\';
                (byte, 1)
            }
            [] => break,
        };
        turned.push(byte);
        from += length;
    }
    (turned, is_whole)
}

/// A node that a file gives.
#[derive(Default)]
struct Given {
    /// Its type, where the row has one.
    of_type: Option<Vec<u8>>,
    name: Vec<u8>,
    escaped: Option<Escaped>,
    /// Whether each backslash of the row's node is of an escape.
    is_whole: bool,
}

/// The identifiers of a file, in its order.
struct Lines<'p> {
    path: &'p Path,
    file: Box<dyn io::Read>,
    /// What is held of the file, of which the bytes before `at` were read.
    text: Vec<u8>,
    at: usize,
    /// Whether the file is held to its end.
    whole: bool,
    /// Lines read.
    line: u64,
    table: Option<Table>,
    given: Given,
}

impl<'p> Lines<'p> {
    /// The file at `path`, the header of a table read.
    fn open(path: &'p Path) -> Result<Self, Failure> {
        const COMPRESSED: [&[u8]; 2] = [b"\x1F\x8B", b"\x28\xB5\x2F\xFD"];
        let cannot = |e: io::Error| failure::io("read", path, &e).on_existing_file();
        let file: Box<dyn io::Read> = if is_standard_input(path) {
            Box::new(io::stdin())
        } else {
            everygraph_host::no_file(path).map_err(cannot)?;
            Box::new(File::open(path).map_err(cannot)?)
        };
        let mut lines = Self {
            path,
            file,
            text: Vec::with_capacity(HELD),
            at: 0,
            whole: false,
            line: 0,
            table: None,
            given: Given::default(),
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

    /// The line where the next row starts, and its node; `None` at the end.
    fn next(&mut self) -> Result<Option<(u64, &Given)>, Failure> {
        let Some((line, row)) = self.record(self.table.map(|table| table.separator))? else {
            return Ok(None);
        };
        let row = &self.text[row];
        let Some(table) = self.table else {
            self.given.name.clear();
            self.given.name.extend_from_slice(row);
            self.given.is_whole = true;
            return Ok(Some((line, &self.given)));
        };
        let refused = |why: String| Err(invalid(self.path, &format!("line {line} {why}")));
        let (given, count) = match table.node(row) {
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
        if given.name.is_empty() {
            return refused("has no node".to_owned());
        }
        self.given = given;
        Ok(Some((line, &self.given)))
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
    use crate::operations::Names;
    use crate::table::tests::Scratch;

    /// The Python of a file reads what the command reads: a table by its column `node`, whose
    /// rows are whole where it has no other, without the mark of the byte order, and else
    /// each line; as numbers where the graph has numbers.
    #[test]
    fn the_python_of_a_file_reads_it_as_the_command() {
        let dir = Scratch::new("node-set-python");
        let read = |text: &str, names: &Names| {
            let path = dir.join("s.txt");
            std::fs::write(&path, text).unwrap();
            let file = serde_json::json!(path.display().to_string()).to_string();
            let (python, module) = python(&path, names);
            (python.replace(&file, "FILE"), module)
        };
        let of = |text: &str, integers| read(text, &Names(vec![(None, integers)]));
        let types = ["user", "film"].map(|name| (Some(name.to_owned()), true));
        let types = Names(types.into());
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
                r#"[re.sub(rb"\\(x[89a-f][0-9a-f]|[\\tnr])", lambda m: dict(t=b"\t", n=b"\n", r=b"\r").get(m[1].decode(), bytes.fromhex(m[1][1:].decode()) or b"\\"), row["node"].encode()) for row in csv.DictReader(open(FILE, encoding="utf-8-sig", newline=""), delimiter="\t")]"#,
                Some("csv, re"),
            ),
        ] {
            assert_eq!(of(text, integers), (expected.to_owned(), module), "{text}");
        }
        for (text, expected, module) in [
            (
                "film:1\n2\n",
                r#"[(a, c) if b and a in ("user", "film") else line for line in open(FILE, encoding="utf-8-sig").read().split("\n") if line for a, b, c in [line.partition(":")]]"#,
                None,
            ),
            (
                "node_type,node\nfilm,1\n",
                r#"[(row["node_type"], row["node"]) for row in csv.DictReader(open(FILE, encoding="utf-8-sig", newline=""))]"#,
                Some("csv"),
            ),
        ] {
            assert_eq!(read(text, &types), (expected.to_owned(), module), "{text}");
        }
        // The name of a type is any text: here one with quotes, and one that a pipe escapes.
        let types = [r#"the "best""#, r"a\b"].map(|name| (Some(name.to_owned()), false));
        let types = Names(types.into());
        let lines = r#"[(a, c) if b and a in ("the \"best\"", "a\\b") else line for line in"#;
        assert!(read("a\\b:1\n", &types).0.starts_with(lines));
        let table = r#"[(re.sub(rb"\\(x[89a-f][0-9a-f]|[\\tnr])", lambda m: dict(t=b"\t", n=b"\n", r=b"\r").get(m[1].decode(), bytes.fromhex(m[1][1:].decode()) or b"\\"), row["node_type"].encode()).decode(), "#;
        let (python, module) = read("node_type\tnode\na\\\\b\t1\n", &types);
        assert!(python.starts_with(table), "{python}");
        assert_eq!(module, Some("csv, re"));
    }
}
