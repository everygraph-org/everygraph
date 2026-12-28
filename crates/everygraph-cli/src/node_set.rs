// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A set of nodes in a file (`--personalize FILE`): one identifier on each line, or a CSV
//! or TSV table with a column `node`, such as `--out` writes.

use std::borrow::Cow;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read};
use std::path::Path;

use everygraph_core::{ByteSource, Held, Memory, MemoryKind, Reservation};
use everygraph_host::message;
use everygraph_host::table::Nodes;
use everygraph_ingest::ids::Key;

use crate::failure::{self, Failure};
use crate::machine::Limits;

/// The column of a table that names its nodes.
const COLUMN: &[u8] = b"node";

/// The longest line, or row of a table, in bytes: a file with a longer one is no set of
/// nodes, and is not read into memory to say so.
const LONGEST: usize = 1 << 16;

/// The nodes that the file at `path` names, each by its number in the graph of `nodes`, the
/// file at `graph`, held under `memory` within `limits`. One that is there twice is twice
/// in the list: an operation takes them as a set.
///
/// # Errors
///
/// `UnknownNode` when one is not in the graph, with their number; `InvalidInput` when the
/// file names none or is no such file; `IoError`; `InsufficientBudget`.
pub(crate) fn read<S: ByteSource>(
    path: &Path,
    nodes: &Nodes<'_, S>,
    graph: &Path,
    (memory, limits): (&Memory, Limits),
) -> Result<Held<Vec<u32>>, Failure> {
    let refused = |e| {
        failure::memory(&format!("The read of {}", path.display()), limits, &e).on_existing_file()
    };
    let mut held = Reservation::empty(memory, "a set of nodes", MemoryKind::Anonymous);
    // The line, twice while its buffer grows.
    let text = memory
        .reserve(
            "a line of a set of nodes",
            MemoryKind::Anonymous,
            2 * LONGEST as u64,
        )
        .map_err(refused)?;
    let mut lines = Lines::open(path)?;
    let mut ids: Vec<u32> = Vec::new();
    // The first unknown identifier, its line, and how many there are.
    let mut unknown: Option<(String, u64, u64)> = None;
    let mut given = 0;
    while let Some((line, name)) = lines.next()? {
        given += 1;
        let found = nodes.dictionary().lookup(Key::from(name));
        match (
            found.map_err(|e| failure::corrupt(graph, &e))?,
            &mut unknown,
        ) {
            (Some(id), _) => {
                if ids.len() == ids.capacity() {
                    // The old list is there until the new one has its values.
                    let more = ids.capacity().max(1024);
                    let of = |n: usize| 4 * n as u64;
                    held.try_grow(of(ids.capacity() + more)).map_err(refused)?;
                    ids.reserve_exact(more);
                    held.shrink(held.bytes() - of(ids.capacity()));
                }
                ids.push(id.get());
            }
            (None, Some((_, _, more))) => *more += 1,
            (None, unknown) => {
                *unknown = Some((String::from_utf8_lossy(name).into_owned(), line, 1));
            }
        }
    }
    drop((lines, text));
    if let Some((first, line, unknown)) = unknown {
        let (file, graph) = (path.display().to_string(), graph.display().to_string());
        let message = message::unknown_in_file(&first, (&file, line), &graph, (unknown, given));
        return Err(Failure::of(message, failure::UNKNOWN_NODE).on_existing_file());
    }
    if ids.is_empty() {
        return Err(invalid(path, "it names no node"));
    }
    Ok(Held::new(ids, held))
}

/// The Python expression for the identifiers in the file at `path`, numbers when `integers`.
pub(crate) fn python(path: &Path, integers: bool) -> String {
    let file = serde_json::json!(path.display().to_string());
    let of = |name: &str| {
        if integers {
            format!("int({name})")
        } else {
            name.to_owned()
        }
    };
    let table = Lines::open(path).ok().and_then(|lines| lines.table);
    match table {
        Some((b'\t', _)) => format!(
            "[{} for row in csv.DictReader(open({file}), delimiter=\"\\t\")]",
            of("row[\"node\"]")
        ),
        Some(_) => format!(
            "[{} for row in csv.DictReader(open({file}))]",
            of("row[\"node\"]")
        ),
        None if integers => format!("[int(line) for line in open({file}) if line.strip()]"),
        None => format!("[line for line in open({file}).read().splitlines() if line]"),
    }
}

/// A file that names no set of nodes, for `reason`.
fn invalid(path: &Path, reason: &str) -> Failure {
    let headline = format!("Cannot read {}: {reason}.", path.display());
    Failure::new("InvalidInput", headline, failure::INVALID)
        .key("reason", reason)
        .ways(vec![(
            "give one identifier on each line, or a CSV or TSV table with a column node".into(),
            String::new(),
        )])
        .on_existing_file()
}

/// The identifiers of a file, in its order.
struct Lines<'p> {
    path: &'p Path,
    input: BufReader<File>,
    /// The line, or the row of a table, that was read last.
    text: Vec<u8>,
    /// Lines read.
    line: u64,
    /// Of a table, what separates its fields and the place of the column `node`.
    table: Option<(u8, usize)>,
    /// Whether the first line, read to know whether this is a table, is still to be given.
    first: bool,
}

impl<'p> Lines<'p> {
    /// The file at `path`, its first line read.
    fn open(path: &'p Path) -> Result<Self, Failure> {
        const COMPRESSED: [&[u8]; 2] = [b"\x1F\x8B", b"\x28\xB5\x2F\xFD"];
        let cannot = |e: io::Error| failure::io("read", path, &e).on_existing_file();
        everygraph_host::no_file(path).map_err(cannot)?;
        let mut input = BufReader::new(File::open(path).map_err(cannot)?);
        let start = input.fill_buf().map_err(cannot)?;
        if start.contains(&0) || COMPRESSED.iter().any(|magic| start.starts_with(magic)) {
            return Err(invalid(path, "it is not a text file"));
        }
        if start.starts_with(b"\xEF\xBB\xBF") {
            input.consume(3);
        }
        let mut lines = Self {
            path,
            input,
            text: Vec::new(),
            line: 0,
            table: None,
            first: false,
        };
        if lines.more()? {
            lines.table = b",\t".iter().copied().find_map(|separator| {
                let mut at = 0;
                while let Some(name) = field(&lines.text, separator, at).0 {
                    if *name == *COLUMN {
                        return Some((separator, at));
                    }
                    at += 1;
                }
                None
            });
            lines.first = lines.table.is_none();
        }
        Ok(lines)
    }

    /// The next identifier and the line where its row starts; `None` at the end.
    fn next(&mut self) -> Result<Option<(u64, &[u8])>, Failure> {
        if !std::mem::take(&mut self.first) && !self.more()? {
            return Ok(None);
        }
        let start = self.line;
        let Some((separator, at)) = self.table else {
            return Ok(Some((start, &self.text)));
        };
        // A field in quotes may hold the end of a line.
        while field(&self.text, separator, usize::MAX).1 {
            self.text.push(b'\n');
            if !self.append()? {
                let why = format!("the quotes that line {start} opens are not closed");
                return Err(invalid(self.path, &why));
            }
        }
        let name = match field(&self.text, separator, at).0 {
            Some(name) if !name.is_empty() => name.into_owned(),
            _ => return Err(invalid(self.path, &format!("line {start} has no node"))),
        };
        self.text = name;
        Ok(Some((start, &self.text)))
    }

    /// Reads the next line that is not empty into `text`; `false` at the end.
    fn more(&mut self) -> Result<bool, Failure> {
        self.text.clear();
        while self.append()? {
            if !self.text.is_empty() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Adds the next line to `text`, without its end; `false` at the end of the file.
    fn append(&mut self) -> Result<bool, Failure> {
        let room = (LONGEST - self.text.len().min(LONGEST)) as u64 + 1;
        let read = (&mut self.input)
            .take(room)
            .read_until(b'\n', &mut self.text)
            .map_err(|e| failure::io("read", self.path, &e).on_existing_file())?;
        self.line += u64::from(read > 0);
        if self.text.len() > LONGEST {
            let why = format!("line {} is longer than 64 KiB", self.line);
            return Err(invalid(self.path, &why));
        }
        if self.text.last() == Some(&b'\n') && read > 0 {
            self.text.pop();
            if self.text.last() == Some(&b'\r') {
                self.text.pop();
            }
        }
        Ok(read > 0)
    }
}

/// Field `at` of `row`, without its quotes, and whether `row` ends inside quotes.
fn field(row: &[u8], separator: u8, at: usize) -> (Option<Cow<'_, [u8]>>, bool) {
    let (mut start, mut n, mut quoted, mut found) = (0, 0, false, None);
    for (i, &byte) in row.iter().enumerate() {
        // Quotes count in a field that starts with one; two of them inside are one.
        if byte == b'"' && row[start] == b'"' {
            quoted = !quoted;
        } else if byte == separator && !quoted {
            if n == at {
                found = Some(&row[start..i]);
            }
            (start, n) = (i + 1, n + 1);
        }
    }
    if n == at {
        found = Some(&row[start..]);
    }
    let bare = |text: &[u8]| {
        let inside = text.strip_prefix(b"\"")?.strip_suffix(b"\"")?;
        let mut twice = false;
        let one = inside.iter().copied().filter(|&byte| {
            twice = byte == b'"' && !twice;
            !twice
        });
        Some(one.collect())
    };
    let found = found.map(|text| bare(text).map_or(Cow::Borrowed(text), Cow::Owned));
    (found, quoted)
}
