// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The messages of files and inputs: an output in the way, a damaged graph file,
//! invalid rows and identifiers, columns, and a job that is busy.

use std::fmt::Display;
use std::io;
use std::path::Path;

use everygraph_core::ReadError;
use everygraph_core::math::ln;
use everygraph_format::container::{ContainerError, FormatVersion};
use everygraph_ingest::build::{BuildError, Duplicates, infer_direction};
use everygraph_ingest::ids::{DictionaryError, InvalidKeys, MAX_KEY_BYTES};
use everygraph_ingest::parquet::{self, ParquetError};
use everygraph_ingest::text::{
    Compression, Decimal, Delimiter, Doubt, FirstLine, Format, Header, IdType, Layout, Nameless,
    NoEnd, OnInvalid, Problem, ProblemKind, Reading as TableReading, Summary, TextError,
    TextOptions, TimeFormat, TimeUnit, Unclear, integer_of,
};
use everygraph_kernels::operation::{Call, Literal, Value as Arg};
use everygraph_kernels::result::{Fact, FactSpec};
use serde_json::{Value, json};

use super::engine::apart;
use super::{Message, Warning, Way};
use crate::build::{
    Asked, Settled, column_option, settled, text_option, types_option, unit_option,
};
use crate::reading::{direction_option, header_option};
use crate::render::Surface;
use crate::text::{
    self, WIDTH, command, converted, count, counted, cut, listed, option, phrases, printable,
    python_string, shell_word,
};

/// A file in the way of an output (M-5): a graph file (`ours`), or another file.
#[must_use]
pub fn output_exists(path: &str, ours: bool, call: &super::Call) -> Message {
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

/// The name `path` of a table to write, whose ending names no format, for the call `call`.
#[must_use]
pub fn no_format(path: &Path) -> Message {
    let ending = path.extension().map_or_else(
        || "has no extension".to_owned(),
        |e| format!("ends in .{}", e.to_string_lossy()),
    );
    let headline = format!(
        "Cannot tell the format of {}: its name {ending}.",
        path.display()
    );
    let way = format!(
        "a name ending in {}",
        everygraph_io::table::Format::EXTENSIONS
    );
    Message::new("UsageError", headline).ways(vec![Way::phrase(&way, "")])
}

/// A file at `path`, in the way of a result that `call` writes.
#[must_use]
pub fn result_exists(path: &str, call: &super::Call) -> Message {
    Message::new("OutputExists", format!("{path} exists."))
        .key("path", path)
        .key("holds", "a file")
        .ways(vec![
            Way::new(
                "--out FILE",
                &call.with("path=\"FILE\""),
                "write the result under another name",
            ),
            Way::new("--overwrite", &call.with("overwrite=True"), "replace it"),
        ])
}

/// What to do about a path that cannot be read, for `e`.
#[must_use]
pub fn unreadable(e: &io::Error) -> &'static str {
    match e.kind() {
        io::ErrorKind::IsADirectory => "give the path of a file",
        io::ErrorKind::NotSeekable => "write it to a file, then give the path of that file",
        _ => "check the path, and that the file can be read",
    }
}

/// The output `out` that is the file `input`, which the call reads, by any path or link,
/// or that is first written under a name that is: `None` where it is neither. The file
/// would be gone before it is read, so no option replaces it, and another name is the only
/// way: `elsewhere`, as Python writes it.
#[must_use]
pub fn over_input(input: &Path, out: &Path, elsewhere: &str) -> Option<Message> {
    let (path, read) = (out.display(), input.display());
    let why = if everygraph_io::same_file(input, out) {
        format!("it is the same file as the input, {read}")
    } else if everygraph_io::same_file(input, &everygraph_io::partial(out)) {
        let first = everygraph_io::partial(out);
        format!(
            "it is first written as {}, the same file as the input, {read}",
            first.display()
        )
    } else {
        return None;
    };
    let message = Message::new("OutputExists", format!("Cannot write {path}: {why}."))
        .key("path", path.to_string())
        .key("holds", "the input")
        .ways(vec![Way::new(
            "--out FILE",
            elsewhere,
            "write it under another name",
        )]);
    Some(message)
}

/// A graph file that is damaged, in `section` when that is known. A hash says that some bytes
/// are wrong and not what they were, so nothing repairs it.
#[must_use]
pub fn corrupt(path: &str, what: &str, section: Option<&str>) -> Message {
    let verify = command("verify", path, &[]);
    // What is damaged may name a section or a column by the bytes that the file has for it.
    let headline = printable(&format!("{path} is damaged: {what}."));
    Message::new("CorruptFile", headline)
        .key("path", path)
        .key("section", section)
        .ways(vec![
            Way::new(&verify, &verify, "what is damaged"),
            Way::phrase(
                "restore a copy",
                "of the file, or build it again from your data, with everygraph ingest",
            ),
        ])
}

/// A file at `path` that was opened as a graph and is none, is the start of one, or was
/// written by another version of Everygraph, as `e` says; `None` for any other error.
#[must_use]
pub fn not_opened(path: &str, e: &ContainerError) -> Option<Message> {
    if let ContainerError::UnsupportedVersion { file, reads } = e {
        return Some(of_another_version(path, *file, *reads));
    }
    let read_again = Way::phrase("read the input again", "");
    let (what, way) = match e {
        ContainerError::Read(ReadError::OutOfBounds {
            offset,
            len,
            source_len,
        }) => {
            let (ends, needs) = apart(*source_len, offset.saturating_add(*len));
            let what = format!("is damaged: it ends at {ends}, and its contents need {needs}");
            (what, read_again)
        }
        ContainerError::NotAContainer | ContainerError::NotCommitted => {
            let named_one = Path::new(path).extension().is_some_and(|e| e == "eg");
            let edges = Way::new(
                &command("ingest", path, &[]),
                &format!("eg.read({})", python_string(path)),
                "read it as a file of edges",
            );
            let way = if named_one { read_again } else { edges };
            ("is not a graph file".to_owned(), way)
        }
        _ => return None,
    };
    let message = Message::new("CorruptFile", format!("{} {what}.", printable(path)));
    Some(message.key("path", path).ways(vec![way]))
}

/// The graph file at `path` that has the format `file`, where this version reads `reads`. Only
/// the first bytes of a file keep their place in every version, so the message cannot name the
/// input that it was built from.
fn of_another_version(path: &str, file: FormatVersion, reads: FormatVersion) -> Message {
    let again = Way::phrase("build it again", "from your data, with everygraph ingest");
    let (writer, ways) = if file.is_before(reads) {
        ("an earlier", vec![again])
    } else {
        let update = Way::phrase("update", "Everygraph, to the version that wrote the file");
        ("a later", vec![update, again])
    };
    let headline = format!(
        "Cannot read {}: {writer} version of Everygraph wrote it.",
        printable(path)
    );
    let why = format!("The file has format {file}, and this version reads format {reads} only.");
    Message::new("CorruptFile", headline)
        .key("path", path)
        .why(vec![why])
        .ways(ways)
}

/// The two forms of "run the same command again", after `what`.
fn again(what: &str) -> Way {
    Way::new(
        &format!("{what}, then run the same command again"),
        &format!("{what}, then run the same call again"),
        "",
    )
}

/// Why the build that was `asked` for in `budget` bytes refuses its input, `e`, on both
/// surfaces, with the path of the file; `None` for an error that is not of the input: the
/// budget, the disk, the scratch. Its class tells a damaged file (`CorruptFile`) from one that
/// has not what was asked for (`InvalidInput`), and both from options that no file can satisfy
/// (`UsageError`).
#[must_use]
pub fn invalid_input(e: &BuildError, asked: &Asked, budget: u64) -> Option<Message> {
    let mut message = refused_input(e, asked, budget)?;
    let of_text = |e: &TextError| match e {
        TextError::Damaged { .. } => "CorruptFile",
        TextError::SameColumn(_) | TextError::CrossedType(_) => "UsageError",
        _ => "InvalidInput",
    };
    let of_parquet = |e: &ParquetError| match e {
        ParquetError::InvalidInput(_) => "CorruptFile",
        ParquetError::SameColumn(_) | ParquetError::CrossedType(_) => "UsageError",
        _ => "InvalidInput",
    };
    let (class, path) = match e {
        BuildError::Text(e) => (of_text(e), None),
        BuildError::Parquet(ParquetError::InFile { file, cause }) => {
            (of_parquet(cause), Some(file))
        }
        BuildError::Parquet(e) => (of_parquet(e), None),
        _ => ("InvalidInput", None),
    };
    message.class = class;
    let path = path.map_or_else(|| asked.path.display().to_string(), String::clone);
    Some(message.key("path", path))
}

/// [`invalid_input`], before its class and its path.
fn refused_input(e: &BuildError, asked: &Asked, budget: u64) -> Option<Message> {
    let read = Read::of(asked, budget, e);
    Some(match e {
        BuildError::Text(TextError::Budget(_) | TextError::Read(_)) => return None,
        BuildError::Text(e) => read.text(e),
        BuildError::Parquet(ParquetError::Read(_)) => return None,
        BuildError::Parquet(ParquetError::InFile { cause, .. })
            if matches!(**cause, ParquetError::Read(_)) =>
        {
            return None;
        }
        BuildError::Parquet(e) => read.parquet(e),
        BuildError::InputChanged => read.changed(),
        BuildError::InvalidKeys(keys) => read.invalid_keys(keys),
        BuildError::ColumnClash(name) => read.column_clash(name),
        BuildError::TypeColumn(name) => read.type_column(e, name),
        BuildError::TooManyTypes(_) => read.too_many_types(e),
        BuildError::LongList { items, most } => {
            let rows = "leave out some of its rows";
            read.above(
                "a node has",
                (*items, "rows of edges"),
                (*most, "for one node"),
                rows,
            )
        }
        BuildError::Dictionary(DictionaryError::TooManyNodes { count }) => {
            let most = (count - 1, "nodes");
            read.above(
                "it has",
                (*count, "identifiers"),
                most,
                "read a part of its rows",
            )
        }
        _ => return None,
    })
}

/// The name of the column `at`, by which an option asks for it: not one that is there twice, or that
/// is a position.
fn name_of(names: &[String], at: usize) -> Option<&String> {
    let name = names
        .get(at)
        .filter(|name| name.parse::<usize>().is_err())?;
    let mut same = names
        .iter()
        .filter(|other| other.eq_ignore_ascii_case(name));
    (same.nth(1).is_none() && !name.trim().is_empty()).then_some(name)
}

/// The option for the column at `at`, from 0, of `names`: its name, else its place from 1.
fn column_at(names: &[String], at: usize) -> String {
    name_of(names, at).map_or_else(|| (at + 1).to_string(), Clone::clone)
}

/// The call `asked` for, changed so that it reads the table `reading`; its direction is as it was.
/// The two ends are given by their `names`, else by their positions. Where the first line, at
/// `short`, has one name fewer than each row has fields, no name says its column: then the rows are
/// read without it.
fn as_answered(
    asked: &Asked,
    reading: &TableReading,
    names: &[String],
    short: Option<u64>,
) -> Asked {
    let place = |at: usize| Some((at + 1).to_string());
    let mut asked = asked.clone();
    let text = &mut asked.text;
    text.source = Some(column_at(names, reading.source));
    text.target = Some(column_at(names, reading.target));
    if text.node_types.is_some() || short.is_some() {
        text.node_types.clone_from(&reading.node_types);
    }
    if let Some(line) = short {
        text.types = reading
            .types
            .map(|types| types.map(|at| (at + 1).to_string()));
        (text.skip_lines, text.header) = (line, Header::Absent);
        text.weight = reading.weight.and_then(place);
        text.time = reading.time.and_then(place);
    }
    asked
}

/// The options of `then`, one of [`as_answered`], that the call `asked` for does not have: each as
/// Python takes it, and as the command does.
fn options_of(asked: &Asked, then: &Asked, short: Option<u64>) -> Vec<(String, String)> {
    let text = &then.text;
    let mut options = Vec::new();
    if let Some(line) = short {
        options.push((format!("skip_lines={line}"), format!("--skip-lines {line}")));
        let header = |surface| header_option(false, surface).to_owned();
        options.push((header(Surface::Python), header(Surface::Command)));
    }
    let ends = [("source", &text.source), ("target", &text.target)];
    let others = [("weight", &text.weight), ("time", &text.time)];
    let others = others.into_iter().filter(|_| short.is_some());
    options.extend(
        (ends.into_iter().chain(others))
            .filter_map(|(name, at)| Some(column_option(name, at.as_ref()?))),
    );
    let of_types = (["source_type", "target_type"].into_iter())
        .zip(text.types.iter().flatten().filter(|_| short.is_some()));
    options.extend(of_types.map(|(name, at)| column_option(name, at)));
    // The types are given again only where the pair has them in the other order.
    let types = text.node_types.as_ref();
    options.extend(
        (types.filter(|&types| asked.text.node_types.as_ref() != Some(types))).map(types_option),
    );
    if asked.directed.is_none() {
        options.extend(then.directed.map(|is| {
            let option = |surface| direction_option(is, surface).to_owned();
            (option(Surface::Python), option(Surface::Command))
        }));
    }
    options
}

/// Where the table `reading` is the right one.
fn condition(reading: &TableReading, names: &[String], short: Option<u64>) -> String {
    let said = match &reading.nameless {
        // A short first line has no cell for the column.
        Nameless::Rows if short.is_some() => "if the first field of each row is its name",
        Nameless::Rows => "if column 1 numbers or names the rows",
        Nameless::Last => "if the last column has no name",
        Nameless::LastOrTitle => "if it is a title, or the last column has no name",
        Nameless::Ends { with, without } => {
            let none = if with.is_empty() { "no nodes" } else { "none" };
            let called = |at: usize| name_of(names, at).map(|name| printable(name));
            let conditions = [have(with, called, "nodes"), have(without, called, none)];
            let conditions: Vec<_> = conditions.into_iter().flatten().collect();
            return format!("if {}", conditions.join(" and "));
        }
    };
    said.to_owned()
}

/// Of a read that was `asked` for and that took the first column for the numbers of the rows, since
/// the first line, `line`, has one name fewer than each row has fields: the options that read the
/// table `if_last`, whose last column has no name, as Python takes them and as the command does.
pub(crate) fn if_last_has_no_name(
    asked: &Asked,
    line: u64,
    if_last: &TableReading,
) -> (String, String) {
    let mut then = as_answered(asked, if_last, &[], Some(line));
    // Below the first line nothing says a direction.
    then.directed = (then.directed).or(if_last.directed.filter(|&is| is));
    let options = options_of(asked, &then, Some(line));
    let (python, command): (Vec<_>, Vec<_>) = options.into_iter().unzip();
    (python.join(", "), command.join(" "))
}

/// A read that its input refuses: what the messages name of it.
struct Read<'a> {
    asked: &'a Asked,
    /// The budget of the call, in which each way forward is tried.
    budget: u64,
    /// The file, as text shows it.
    file: String,
    /// How it was read; `None` where the refusal came before that was settled.
    layout: Option<Layout>,
    /// Those of its first rows that are not valid, read so; `None` where they were refused.
    invalid: Option<u64>,
    /// Whether its first rows, read so, are of a table.
    is_table: bool,
}

impl<'a> Read<'a> {
    fn of(asked: &'a Asked, budget: u64, e: &BuildError) -> Self {
        let settled = match e {
            BuildError::Text(TextError::NotATable { .. } | TextError::Format(..)) => None,
            BuildError::Text(e) => Settled::of(e).or_else(|| settled(asked, budget)),
            _ => settled(asked, budget),
        };
        let is_table = settled.as_ref().is_some_and(Settled::is_table);
        let refused = matches!(e, BuildError::Text(e) if Settled::of(e).is_some());
        let invalid = (settled.as_ref().filter(|_| !refused)).map(Settled::invalid);
        let layout = match e {
            BuildError::Text(TextError::NotATable { layout, .. }) => Some(Layout::clone(layout)),
            _ => settled.map(|settled| settled.layout),
        };
        Self {
            asked,
            budget,
            file: printable(&asked.path.display().to_string()),
            layout,
            invalid,
            is_table,
        }
    }

    /// The call that was made, `change`d: what a way forward asks for. `None` where that is no
    /// way: the file is then refused from its first lines, or for what an end may be; or other
    /// columns are its source and its target, or its header is a row or a row its header, so that
    /// the graph is another.
    fn changed_to(&self, change: impl FnOnce(&mut Asked)) -> Option<(String, Settled)> {
        let mut asked = self.asked.clone();
        change(&mut asked);
        let then = settled(&asked, self.budget).filter(|then| then.has_ends)?;
        let table = |l: &Layout| (l.source, l.target, l.header.is_some());
        let same = (self.layout.as_ref()).is_none_or(|layout| table(layout) == table(&then.layout));
        same.then(|| (asked.again(), then))
    }

    /// The way that adds the option `command` to a command, whose call is `change`d.
    fn adding(&self, command: &str, note: &str, change: impl FnOnce(&mut Asked)) -> Option<Way> {
        let (python, _) = self.changed_to(change)?;
        Some(Way::new(command, &python, note))
    }

    /// The way that reads the values of a column in another form, by the option `name` with
    /// `value`: every one of the first rows is then valid, or more of them than before.
    fn in_form(
        &self,
        (name, value): (&str, &str),
        note: &str,
        change: impl FnOnce(&mut Asked),
    ) -> Option<Way> {
        let (python, then) = self.changed_to(change)?;
        let more = self.invalid.is_none_or(|before| then.invalid() < before);
        let (_, command) = text_option(name, value);
        (more || then.invalid() == 0).then(|| Way::new(&command, &python, note))
    }

    /// The call that was made, `change`d so that its first rows are of a table, and what they
    /// are then: a way that makes another table of the file.
    fn table_of(&self, change: impl FnOnce(&mut Asked)) -> Option<(Asked, Settled)> {
        let mut asked = self.asked.clone();
        change(&mut asked);
        let then = settled(&asked, self.budget).filter(Settled::is_table)?;
        Some((asked, then))
    }

    /// The way past the title above a table, and its lines. Rows of figures under a line of words
    /// are a table where the file was read to its end (`to_its_end`): lines that are only not
    /// valid are no title. With a `mark` the table is one by it, and the first line alone may be the title of
    /// rows without a header, when all of these are valid.
    fn below_title(&self, to_its_end: bool, mark: Option<Delimiter>) -> Option<(u64, Way)> {
        const TITLE: u64 = 40;
        let from = self.asked.text.skip_lines + 1;
        let below = |lines| {
            let (asked, then) = self.table_of(|asked| {
                asked.text.skip_lines = lines;
                asked.text.delimiter = mark.unwrap_or(asked.text.delimiter);
            })?;
            let sure = then.layout.first_line != FirstLine::Guessed || !to_its_end;
            let has_rows_only = mark.is_some() && lines == from && then.invalid() == 0;
            (then.layout.header.is_some() && sure || has_rows_only).then_some((
                lines,
                asked,
                then.layout.header,
            ))
        };
        let mut found = (from..from + TITLE).find_map(below)?;
        // The empty lines between the title and the table are of the title.
        while let Some(next) = below(found.0 + 1).filter(|next| next.2 == found.2) {
            found = next;
        }
        let (lines, mut asked, _) = found;
        let note = format!("its table starts on line {}", lines + 1);
        let mut command = format!("--skip-lines {lines}");
        if let Some(mark) = mark {
            // Below the title the mark may be clear without its option.
            let alone = self.table_of(|asked| asked.text.skip_lines = lines);
            match alone.filter(|(_, then)| then.layout.delimiter == mark) {
                Some((alone, _)) => asked = alone,
                None => {
                    command = format!("{command} {}", text_option("separator", &mark.name()?).1);
                }
            }
        }
        Some((lines, Way::new(&command, &asked.again(), &note)))
    }

    /// The options that read a table by one of the answers to what one of its columns is
    /// ([`as_answered`]).
    fn as_reading(
        &self,
        reading: &TableReading,
        names: &[String],
        short: Option<u64>,
    ) -> Option<Way> {
        let mut asked = as_answered(self.asked, reading, names, short);
        let then = settled(&asked, self.budget).filter(Settled::may_be_table)?;
        // What a first line that is passed over says of it, or the `->` between the ends.
        let (says, _) = infer_direction(&then.layout, None);
        asked.directed = (asked.directed).or(reading.directed.filter(|&is| is != says));
        let options = options_of(self.asked, &asked, short);
        let command: Vec<String> = options.into_iter().map(|(_, command)| command).collect();
        let note = condition(reading, names, short);
        Some(Way::new(&command.join(" "), &asked.again(), &note))
    }

    /// The first line leaves a column without a name: the options of each of `readings`, and the
    /// `cure` of the program that wrote it, where one is known.
    fn nameless(
        &self,
        e: &dyn Display,
        readings: &[TableReading],
        short: Option<u64>,
        cure: Option<Way>,
    ) -> Message {
        let ways = readings
            .iter()
            .filter_map(|reading| self.as_reading(reading, &[], short));
        let ways = ways.chain(cure).chain([name_ends()]).collect();
        self.cannot(e).key("reason", e.to_string()).ways(ways)
    }

    /// An end of the edges may be none: the options of the table by each answer.
    fn doubtful(&self, e: &dyn Display, doubt: &Doubt, short: Option<u64>) -> Message {
        // Past a first line that lacks a name the columns have none.
        let names = if short.is_some() {
            &[]
        } else {
            &doubt.names[..]
        };
        let ways = (doubt.readings.iter())
            .filter_map(|reading| self.as_reading(reading, names, short))
            .chain([name_ends()]);
        // A column of integers that lacks one, as pandas writes it, has nodes.
        let as_integers = matches!(&doubt.sign, NoEnd::Type(of) if of == "DOUBLE")
            .then(|| as_integers(&doubt.column));
        let in_place = match &doubt.sign {
            NoEnd::Between {
                instead,
                directed,
                is_in_first_line,
                ..
            } => (instead.iter())
                .map(|&(mark, ends)| {
                    let mut then = self.asked.clone();
                    let [source, target] = ends.map(|at| Some((at + 1).to_string()));
                    (then.text.source, then.text.target) = (source, target);
                    then.directed = then.directed.or(*directed);
                    let options = options_of(self.asked, &then, None);
                    in_place_of_arrows(mark, *is_in_first_line, options)
                })
                .collect(),
            _ => Vec::new(),
        };
        let ways = (in_place.into_iter()).chain(ways).chain(as_integers);
        self.cannot(e)
            .key("column", doubt.column.as_str())
            .key("reason", e.to_string())
            .why(vec![
                "No name says the ends, and the first two columns are not surely those.".to_owned(),
            ])
            .ways(ways.collect())
    }

    /// The ways past a first line that is a title of rows: one where what is under it says whether
    /// it names the columns, else one for each answer (`from;to;2025;2026`).
    fn below_first_line(&self) -> Vec<Way> {
        let lines = self.asked.text.skip_lines + 1;
        let under = self.table_of(|asked| asked.text.skip_lines = lines);
        if let Some((asked, then)) = under
            && then.layout.first_line == FirstLine::Sure
            && then.invalid() == 0
        {
            let note = format!("its table starts on line {}", lines + 1);
            let command = format!("--skip-lines {lines}");
            return vec![Way::new(&command, &asked.again(), &note)];
        }
        let read = |header, note: &str| {
            let (asked, then) = self.table_of(|asked| {
                asked.text.skip_lines = lines;
                asked.text.header = header;
            })?;
            let option = header_option(header == Header::Present, Surface::Command);
            let command = format!("--skip-lines {lines} {option}");
            let note = format!("if line {} {note}", lines + 1);
            (then.invalid() == 0).then(|| Way::new(&command, &asked.again(), &note))
        };
        [
            read(Header::Present, "names the columns"),
            read(Header::Absent, "is an edge"),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    /// The ways that make a table of a file whose first rows are of none: past the title above
    /// it ([`below_title`](Self::below_title)), else by a separator that is not looked for.
    fn other_table(&self, to_its_end: bool) -> Vec<Way> {
        const OTHERS: [&str; 7] = [":", "^", "~", ";", ",", "|", "tab"];
        if self.is_table {
            return Vec::new();
        }
        if let Some((_, way)) = self.below_title(to_its_end, None) {
            return vec![way];
        }
        let by = |name: &&str| {
            let separator = Delimiter::named(name)?;
            let (asked, _) = self.table_of(|asked| asked.text.delimiter = separator)?;
            let (_, command) = text_option("separator", name);
            let note = format!("if {name} separates its columns");
            Some(Way::new(&command, &asked.again(), &note))
        };
        OTHERS.iter().find_map(by).into_iter().collect()
    }

    /// The way that says whether the first line `is` a header; else it is a row that is valid.
    fn header(&self, is: bool, note: &str) -> Option<Way> {
        let header = if is { Header::Present } else { Header::Absent };
        let of_types = |types: &Option<[String; 2]>| {
            self.table_of(|asked| {
                asked.text.header = header;
                asked.text.node_types.clone_from(types);
            })
        };
        let mut command = header_option(is, Surface::Command).to_owned();
        let types = &self.asked.text.node_types;
        // The names that it has then may be those of the types in the other order.
        let (asked, then) = of_types(types).or_else(|| {
            let mut types = types.clone()?;
            types.reverse();
            command = format!("{command} {}", types_option(&types).1);
            of_types(&Some(types))
        })?;
        if !is && then.invalid() > 0 {
            return None;
        }
        Some(Way::new(&command, &asked.again(), note))
    }

    /// The options that say which mark of `number` is of the decimals, and what it is then.
    fn decimals(&self, number: &Unclear) -> Vec<Way> {
        let way = |(decimal, value): &(Decimal, String)| {
            let note = format!("{} is {value}", printable(&number.value));
            let option = ("decimal", decimal.name());
            self.in_form(option, &note, |asked| asked.text.decimal = Some(*decimal))
        };
        number.read_as.iter().filter_map(way).collect()
    }

    /// The options that read `value` as a time in each of `formats`.
    fn formats(&self, value: &str, formats: &[TimeFormat]) -> Vec<Way> {
        let way = |format: &TimeFormat| {
            let micros = format.read(value.as_bytes())?;
            let date = text::date(micros.checked_mul(1000)?);
            let note = format!("{} is {date}", printable(value));
            let option = ("time_format", &*format.to_string());
            self.in_form(option, &note, |asked| {
                asked.text.time_format = Some(*format);
            })
        };
        formats.iter().filter_map(way).collect()
    }

    /// The options `left`, each as Python and as the command writes it, without which the call
    /// is `change`d: `--weight 3 and --time 4`.
    fn without(
        &self,
        left: &[(String, String)],
        change: impl FnOnce(&mut Asked),
    ) -> Option<[String; 2]> {
        self.changed_to(change)?;
        let join = |of: fn(&(String, String)) -> &str| {
            left.iter().map(of).collect::<Vec<_>>().join(" and ")
        };
        Some([join(|(_, command)| command), join(|(python, _)| python)])
    }

    /// `Cannot read FILE: REASON.`
    fn cannot(&self, reason: impl Display) -> Message {
        let reason = printable(&reason.to_string());
        Message::new(
            "InvalidInput",
            format!("Cannot read {}: {reason}.", self.file),
        )
    }

    /// The input is above a limit of this version: `what` it has, the least that it has of
    /// them, and the most that a graph holds. The way is to `change` it.
    fn above(&self, what: &str, least: (u64, &str), most: (u64, &str), change: &str) -> Message {
        let [has, holds] = [least, most].map(|(n, of)| format!("{} {of}", count(n)));
        self.cannot(format!(
            "{what} at least {has}, and a graph holds at most {holds}"
        ))
        .ways(vec![again(change)])
    }

    /// The ways that separate the columns by one of `marks`, for a file that does not say which:
    /// by itself, or below a title that has no column by it. A mark that finds the table further
    /// down than another reads a header as a title too, and one that leaves rows that are not
    /// valid is of the title and not of the table.
    /// With the marks that these are of.
    fn separators(&self, marks: &[Delimiter]) -> (Vec<Delimiter>, Vec<Way>) {
        let (mut ways, mut below) = (Vec::new(), Vec::new());
        for &mark in marks {
            match self.separated(mark) {
                Some((invalid, way)) => ways.push((invalid, (mark, way))),
                None => below.extend(
                    (self.below_title(false, Some(mark))).map(|(lines, way)| (lines, (mark, way))),
                ),
            }
        }
        let first = below.iter().map(|&(lines, _)| lines).min();
        ways.retain(|&(invalid, _)| invalid == 0 || first.is_none());
        below.retain(|&(lines, _)| Some(lines) == first);
        ways.into_iter().chain(below).map(|(_, way)| way).unzip()
    }

    /// The way that separates the columns by `mark`, with what these then are; and the first rows
    /// that are not valid so.
    fn separated(&self, mark: Delimiter) -> Option<(u64, Way)> {
        let name = mark.name()?;
        let (asked, then) = self.table_of(|asked| asked.text.delimiter = mark)?;
        let columns = counted(then.layout.columns as u64, "column", "columns");
        let first = then.layout.header.as_ref().map(|names| names.join(" | "));
        let note = match first {
            Some(names) => format!("{columns}: {names}"),
            None => columns,
        };
        let (_, command) = text_option("separator", &name);
        let way = Way::new(&command, &asked.again(), &cut(&printable(&note), 52));
        Some((then.invalid(), way))
    }

    /// The option that asks for the identifiers as `ids`, and what it does.
    fn ids(&self, ids: IdType) -> Option<Way> {
        let note = match ids {
            IdType::Signed => "read them as signed integers",
            _ => "read every identifier as text",
        };
        self.ids_with(ids, note)
    }

    fn ids_with(&self, ids: IdType, note: &str) -> Option<Way> {
        let option = format!("--ids {}", ids.name());
        self.adding(&option, note, |asked| asked.text.ids = ids)
    }

    /// The option that reads the identifiers as text, unless one of those that `summary` shows
    /// is longer than text may be. As text an integer that a program wrote as a decimal is
    /// another node than the integer.
    fn as_text(&self, summary: &Summary) -> Option<Way> {
        let too_long = |p: &Problem| p.span.as_ref().is_some_and(|s| s.len() > MAX_KEY_BYTES);
        if summary.problems.iter().any(too_long) {
            return None;
        }
        let shown = |p: &Problem| {
            Some(String::from_utf8_lossy(p.excerpt.get(p.span.clone()?)?).into_owned())
        };
        let of_layout = self
            .layout
            .as_ref()
            .and_then(|layout| layout.ids.iter().find_map(|ids| ids.decimal.clone()));
        let mut written = of_layout
            .into_iter()
            .chain(summary.problems.iter().filter_map(shown));
        let two = written
            .find_map(|id| Some(format!("{id} and {} are then two nodes", integer_of(&id)?)));
        match two {
            Some(two) => self.ids_with(
                IdType::String,
                &format!("read them as text: {}", printable(&two)),
            ),
            None => self.ids(IdType::String),
        }
    }

    /// The option that reads times as seconds.
    fn seconds(&self) -> Option<Way> {
        self.adding("--time-unit s", "read them as seconds", |asked| {
            asked.text.time_unit = Some(TimeUnit::Seconds);
        })
    }

    /// The options that ask for `role`, as each surface writes them; none when it was not
    /// asked for. The unit goes with the time that it is of.
    fn options_of(&self, role: Role) -> Vec<(String, String)> {
        let text = &self.asked.text;
        let column = |name, column: &Option<String>| Some(column_option(name, column.as_ref()?));
        match role {
            Role::Weight => (column("weight", &text.weight).into_iter())
                .chain((text.decimal).map(|decimal| text_option("decimal", decimal.name())))
                .collect(),
            Role::Time => (column("time", &text.time).into_iter())
                .chain(text.time_unit.map(unit_option))
                .chain((text.time_format).map(|f| text_option("time_format", &f.to_string())))
                .collect(),
            Role::Types => (text.types.iter().flatten())
                .zip(["source_type", "target_type"])
                .map(|(column, name)| column_option(name, column))
                .collect(),
        }
    }

    /// The way of the same table without the columns `roles`.
    fn leave_out(&self, roles: &[Role]) -> Option<Way> {
        let left: Vec<_> = roles
            .iter()
            .flat_map(|&role| self.options_of(role))
            .collect();
        if left.is_empty() {
            return None;
        }
        let [command, python] = self.without(&left, |asked| {
            roles.iter().for_each(|role| role.leave(&mut asked.text));
        })?;
        Some(leave_out(&command, &python))
    }

    fn text(&self, e: &TextError) -> Message {
        match e {
            TextError::InvalidRows(rows) => self.invalid_rows(rows),
            TextError::NotATable { first, .. } => self.no_table(e, first),
            TextError::Format(format, compression) => self.other_format(*format, *compression),
            TextError::Empty(comments) => {
                let mut ways = vec![match self.asked.text.skip_lines {
                    0 => Way::phrase("check the step that wrote it", ""),
                    n => leave_out(&format!("--skip-lines {n}"), &format!("skip_lines={n}")),
                }];
                let mut why = Vec::new();
                if let Some(first) = &comments.first {
                    let lines = counted(comments.lines, "comment", "comments");
                    let first = printable(first);
                    why.push(format!("It has {lines}, the first: {}", cut(&first, 40)));
                }
                if comments.may_be_rows {
                    let rows = self.adding("--no-comments", "read every line as a row", |asked| {
                        asked.text.comments = false;
                    });
                    ways.splice(0..0, rows);
                }
                self.cannot(e)
                    .key("reason", e.to_string())
                    .why(why)
                    .ways(ways)
            }
            TextError::FirstLineTooLong { .. } => {
                self.cannot(e)
                    .key("reason", e.to_string())
                    .ways(vec![Way::phrase(
                        "check that it is a text file with one edge in each row",
                        "",
                    )])
            }
            TextError::FractionOfTime {
                column,
                line,
                value,
                ..
            } => {
                let value = cut(&printable(value), 40);
                let ways = [self.seconds(), self.leave_out(&[Role::Time])];
                self.cannot(e)
                    .key("column", column.as_str())
                    .why(vec![format!("{}:{line} is {value}.", self.file)])
                    .ways(ways.into_iter().flatten().collect())
            }
            TextError::OtherDates {
                column,
                line,
                value,
                formats,
                ..
            } => {
                let formats: Vec<TimeFormat> = formats.iter().map(|(format, _)| *format).collect();
                let ways = self.formats(value, &formats).into_iter();
                self.cannot(e)
                    .key("column", column.as_str())
                    .key("line", *line)
                    .ways(ways.chain(self.leave_out(&[Role::Time])).collect())
            }
            TextError::UnclearNumbers {
                column,
                line,
                number,
                ..
            } => {
                let ways = self.decimals(number);
                self.cannot(e)
                    .key("column", column.as_str())
                    .key("line", *line)
                    .ways(ways)
            }
            TextError::LostDigits {
                column,
                line,
                value,
            } => {
                let value = cut(&printable(value), 40);
                self.cannot(e)
                    .key("column", column.as_str())
                    .why(vec![
                        format!("{}:{line} is {value}.", self.file),
                        MISSING.to_owned(),
                    ])
                    .ways(vec![as_integers(column)])
            }
            TextError::UnclearSeparator(marks) => {
                let by_hand = Way::new(
                    "--separator MARK",
                    "separator=\"MARK\"",
                    "the mark between its columns",
                );
                let (read, ways) = self.separators(marks);
                // One by which the table cannot be read is not named.
                let e =
                    TextError::UnclearSeparator(if read.is_empty() { marks.clone() } else { read });
                // `0: 1 2 3`
                let lists = marks.contains(&Delimiter::Byte(b':'));
                let lists = lists.then(|| Way::phrase(NEIGHBOURS, ""));
                let ways = lists.into_iter().chain(or(ways, by_hand)).collect();
                (self.cannot(&e).key("reason", e.to_string())).ways(ways)
            }
            TextError::InBrackets {
                line,
                row,
                or_blanks,
            } => {
                let by_blanks = (or_blanks.then(|| self.separated(Delimiter::Whitespace)))
                    .flatten()
                    .map(|(_, way)| Way {
                        note: "if blanks separate its columns".to_owned(),
                        ..way
                    });
                let shown = format!("{}:{line} is {}.", self.file, cut(&printable(row), 60));
                (self.cannot(e).key("reason", e.to_string()))
                    .why(vec![shown])
                    .ways((by_blanks.into_iter()).chain([
                        Way::phrase("take the brackets off, one edge in each line: 1,2", ""),
                        Way::phrase(
                            "put a name that has a comma or a blank in quotes: \"Boston (MA, USA)\"",
                            "",
                        ),
                    ]).collect())
            }
            TextError::Title { line, .. } => {
                let above = line - 1;
                let below = self.table_of(|asked| asked.text.skip_lines = above);
                let below = below.map(|(asked, _)| {
                    let note = format!("its table starts on line {line}");
                    Way::new(&format!("--skip-lines {above}"), &asked.again(), &note)
                });
                let mut ways: Vec<_> = below.into_iter().collect();
                ways.extend(self.header(true, "if the first line names the columns"));
                ways.extend(self.header(false, "if the first line is an edge"));
                if ways.is_empty() {
                    ways.push(Way::phrase("remove the lines above the table", ""));
                }
                self.cannot(e).key("reason", e.to_string()).ways(ways)
            }
            TextError::Doubtful { doubt, short, .. } => self.doubtful(e, doubt, *short),
            TextError::Nameless {
                names,
                line,
                readings,
                ..
            } => {
                // pandas writes the numbers of the rows in a first column without a name.
                let passes_first = |reading: &TableReading| match &reading.nameless {
                    Nameless::Rows => true,
                    Nameless::Ends { without, .. } => without.contains(&0),
                    _ => false,
                };
                let cure = (names.is_none() && readings.iter().any(passes_first)).then(|| {
                    let note = "in pandas, when it writes the file";
                    Way::phrase("df.to_csv(path, index=False)", note)
                });
                self.nameless(e, readings, names.map(|_| *line), cure)
            }
            TextError::UnitOfDates { column } => {
                let unit = self.asked.text.time_unit.map(unit_option);
                let left = unit.map(|(python, command)| leave_out(&command, &python));
                self.cannot(e)
                    .key("column", column.as_str())
                    .ways(left.into_iter().collect())
            }
            TextError::UnknownColumn { name, header } => {
                self.unknown(e, name, ("The header has", header))
            }
            TextError::NoHeader { name } => {
                let mut ways = self.other_table(false);
                ways.extend([
                    Way::phrase("give the column by its position, from 1", ""),
                    Way::phrase("add a header line that names the columns", ""),
                ]);
                self.cannot(e).key("column", name.as_str()).ways(ways)
            }
            TextError::BeyondColumns { position, columns } => {
                let way = match columns {
                    1 => "write one edge in each row: its source, then its target".to_owned(),
                    n => format!("give a position from 1 to {n}"),
                };
                let ways = match columns {
                    1 => {
                        let table = self.other_table(false);
                        match table.is_empty() {
                            true => self.below_first_line(),
                            false => table,
                        }
                    }
                    _ => Vec::new(),
                };
                self.cannot(e)
                    .key("column", format!("column {position}"))
                    .ways(or(ways, Way::phrase(&way, "")))
            }
            TextError::SameColumn(name) => {
                self.cannot(e)
                    .key("column", name.as_str())
                    .ways(vec![Way::phrase(
                        "name two columns: one for the source, one for the target",
                        "",
                    )])
            }
            TextError::CrossedType(crossed) => {
                // A column that is no end may have the name of the type by chance.
                let by_chance = crossed.role.is_none();
                let at = crossed.ends[usize::from(!crossed.of_source)];
                let nodes = format!("nodes of type {}", printable(&crossed.column));
                let called = |at| name_of(&crossed.names, at).map(|name| printable(name));
                let when = |what: &str| {
                    let has = have(&[at], called, what).filter(|_| by_chance);
                    has.map(|has| format!("if {has}")).unwrap_or_default()
                };
                let way = crossed.right.clone().map(|types| {
                    let (_, command) = types_option(&types);
                    let mut asked = self.asked.clone();
                    asked.text.node_types = Some(types);
                    Way::new(&command, &asked.again(), &when(&format!("no {nodes}")))
                });
                let other = || Way::phrase("name the types as no other column", "");
                let as_given = by_chance.then(|| {
                    let mut asked = self.asked.clone();
                    let [source, target] = crossed.ends.map(|at| column_at(&crossed.names, at));
                    (asked.text.source, asked.text.target) = (Some(source), Some(target));
                    let options = options_of(self.asked, &asked, None).into_iter();
                    let command: Vec<_> = options.map(|(_, command)| command).collect();
                    Way::new(&command.join(" "), &asked.again(), &when(&nodes))
                });
                let ways = [way.unwrap_or_else(other)].into_iter().chain(as_given);
                self.cannot(e)
                    .key("column", crossed.column.as_str())
                    .ways(ways.collect())
            }
            TextError::OfNodes(column) => self.cannot(e).key("column", column.as_str()).ways(vec![
                Way::phrase(
                    "give the table of the edges, whose header has :START_ID and :END_ID",
                    "",
                ),
                Way::new(
                    "name the two columns of an edge with --source and --target",
                    "name the two columns of an edge with source= and target=",
                    "",
                ),
            ]),
            TextError::NoColumnLeft(columns) => {
                // Of more than two columns none can be left out that is known to be an end.
                let way = match columns {
                    2 => self.leave_out(&[Role::Weight, Role::Time]),
                    _ => None,
                };
                let mut ways = self.other_table(false);
                if ways.is_empty() && *columns > 2 {
                    ways.extend(self.below_first_line());
                }
                self.cannot(e)
                    .key("reason", e.to_string())
                    .ways(or(ways, way.unwrap_or_else(name_ends)))
            }
            e => {
                (self.cannot(e).key("reason", e.to_string())).ways(vec![again("correct the file")])
            }
        }
    }

    /// No column is named `name`: those that there are, after what says it of them.
    fn unknown(&self, e: &dyn Display, name: &str, (are, names): (&str, &[String])) -> Message {
        const SHOWN: usize = 20;
        let mut parts = name.split([',', '+']).map(str::trim);
        if name.contains([',', '+']) && parts.all(|part| names.iter().any(|n| n == part)) {
            return self.key_of_columns(name);
        }
        let shown: Vec<String> = names.iter().take(SHOWN).map(|n| printable(n)).collect();
        let more = match names.len().saturating_sub(SHOWN) {
            0 => String::new(),
            more => format!(", and {more} more"),
        };
        let ways = self.other_table(false);
        let one = Way::phrase("name one of them, or give its position, from 1", "");
        self.cannot(e)
            .why(vec![format!("{are}: {}{more}.", shown.join(", "))])
            .key("column", name)
            .ways(or(ways, one))
    }

    /// The columns `names` that together name a node, as a chain and an address do: an end of an
    /// edge is one column.
    fn key_of_columns(&self, names: &str) -> Message {
        self.cannot(format!(
            "{} are more than one column, and an end of an edge is one",
            printable(names)
        ))
        .key("column", names)
        .ways(vec![one_text_column()])
    }

    /// Files in Parquet that are no table of edges, or of which rows are not valid.
    fn parquet(&self, e: &ParquetError) -> Message {
        // What a text says too.
        let same = match e {
            ParquetError::BeyondColumns {
                position,
                columns: 1,
                of_nodes: true,
            } => {
                let asked = self.asked.node_id.as_ref();
                let left = asked.map(|column| column_option("node_id", column));
                let way = left.map(|(python, command)| leave_out(&command, &python));
                return (self.cannot(e).key("column", format!("column {position}")))
                    .ways(way.into_iter().collect());
            }
            ParquetError::BeyondColumns {
                position, columns, ..
            } => TextError::BeyondColumns {
                position: *position,
                columns: *columns,
            },
            ParquetError::Doubtful(doubt) => return self.doubtful(e, doubt, None),
            ParquetError::Nameless(readings) => return self.nameless(e, readings, None, None),
            ParquetError::NoColumnLeft(columns) => TextError::NoColumnLeft(*columns),
            ParquetError::SameColumn(name) => TextError::SameColumn(name.clone()),
            ParquetError::OfNodes(column) => TextError::OfNodes(column.clone()),
            ParquetError::CrossedType(crossed) => TextError::CrossedType(crossed.clone()),
            ParquetError::UnitOfDates(column) => TextError::UnitOfDates {
                column: column.clone(),
            },
            ParquetError::UnknownColumn { name, columns } => {
                return self.unknown(e, name, ("Its columns are", columns));
            }
            _ => return self.of_parquet(e),
        };
        self.text(&same)
    }

    /// What only a file in Parquet says.
    fn of_parquet(&self, e: &ParquetError) -> Message {
        let again = Way::phrase("write it again, with DuckDB, pandas or Polars", "");
        let ways =
            match e {
                ParquetError::NameTwice { name, positions } => {
                    let [first, next] = [positions[0], positions[1]];
                    return (self.cannot(e).key("column", name.as_str()))
                        .why(vec![format!("Columns {first} and {next} have that name.")])
                        .ways(vec![Way::phrase(
                            "give the position of the one to read, from 1",
                            "",
                        )]);
                }
                ParquetError::InvalidRows(rows) => return self.invalid_parquet_rows(rows),
                ParquetError::Changed => return self.changed(),
                ParquetError::InFile { file, cause } => {
                    let one = Self {
                        file: printable(file),
                        layout: self.layout.clone(),
                        ..*self
                    };
                    return one.parquet(cause);
                }
                ParquetError::Codec(_) => {
                    let to = self.file.strip_suffix(".parquet").unwrap_or(&self.file);
                    let copy = format!(
                        "COPY (FROM '{}') TO '{}-zstd.parquet' (CODEC zstd)",
                        self.file.replace('\'', "''"),
                        to.replace('\'', "''")
                    );
                    let note = "write it again with zstd, which is read";
                    vec![Way::phrase(
                        &format!("duckdb -c {}", shell_word(&copy)),
                        note,
                    )]
                }
                ParquetError::FractionOfTime(column) => {
                    let ways = [self.seconds(), self.leave_out(&[Role::Time])];
                    return (self.cannot(e).key("column", column.as_str()))
                        .ways(ways.into_iter().flatten().collect());
                }
                ParquetError::WrongType { column, of, role }
                    if matches!(&**of, "DOUBLE" | "FLOAT")
                        && !matches!(*role, "a weight" | "a time") =>
                {
                    return (self.cannot(e).key("column", column.as_str()))
                        .why(vec![MISSING.to_owned()])
                        .ways(vec![as_integers(column)]);
                }
                ParquetError::WrongType { column, role, .. } => {
                    let types = match *role {
                        "a weight" => "a weight has numbers",
                        "a time" => "a time has timestamps, dates or whole numbers",
                        _ => "identifiers are integers or text",
                    };
                    return (self.cannot(e).key("column", column.as_str())).ways(vec![
                        Way::phrase(&format!("name another column: {types}"), ""),
                    ]);
                }
                ParquetError::IdsOfType { column, .. } => {
                    let ids = self.asked.text.ids.name();
                    let way = leave_out(&format!("--ids {ids}"), &format!("ids=\"{ids}\""));
                    return (self.cannot(e).key("column", column.as_str())).ways(vec![way]);
                }
                ParquetError::NotParquet => vec![Way::phrase(
                    "write it as Parquet, with DuckDB, pandas or Polars",
                    "",
                )],
                ParquetError::TypesAndNodes => self
                    .asked
                    .nodes
                    .iter()
                    .map(|nodes| {
                        let nodes = nodes.to_string_lossy();
                        let python = format!("nodes={}", python_string(&nodes));
                        leave_out(&format!("--nodes {}", shell_word(&nodes)), &python)
                    })
                    .collect(),
                ParquetError::TwoTypes(_) => vec![Way::phrase(
                    "write the two columns with one type: integers, or text",
                    "",
                )],
                ParquetError::OtherType { column, .. } => {
                    return (self.cannot(e).key("column", column.as_str())).ways(vec![
                        Way::phrase("give that column one type in all the files", ""),
                    ]);
                }
                ParquetError::Folder { .. } => vec![Way::phrase(
                    "leave out that folder with a pattern, or give it a value",
                    "",
                )],
                _ => vec![again],
            };
        (self.cannot(e).key("reason", e.to_string())).ways(ways)
    }

    /// Files in Parquet of which rows are not valid: each problem at its row, counted from 1,
    /// and how many there are.
    fn invalid_parquet_rows(&self, summary: &parquet::Summary) -> Message {
        let file = |p: &parquet::Problem| {
            let named = summary.files.iter().find(|&&(file, _)| file == p.file);
            named.map_or_else(
                || self.asked.path.display().to_string(),
                |(_, name)| name.clone(),
            )
        };
        let mut why: Vec<String> = (summary.problems.iter())
            .map(|p| {
                let row = count(p.row + 1);
                format!(
                    "{}, row {row}: {}",
                    printable(&file(p)),
                    printable(&p.to_string())
                )
            })
            .collect();
        let invalid = summary.invalid_rows;
        let shown = u64::try_from(summary.problems.len()).unwrap_or(u64::MAX);
        if invalid > shown {
            why.push(format!("and {} more", count(invalid - shown)));
        }
        let rows = summary.rows + summary.node_rows + invalid;
        why.push(format!(
            "Every row was checked: {}, {} of them invalid.",
            counted(rows, "row", "rows"),
            count(invalid)
        ));
        let (what, them) = match invalid {
            1 => ("1 row is not valid".to_owned(), "it"),
            n => (format!("{} rows are not valid", count(n)), "them"),
        };
        let fewer = counted(invalid, "row", "rows");
        let skip = self.skip(&format!("leave {them} out: the graph has {fewer} fewer"));
        let problems: Vec<Value> = (summary.problems.iter())
            .map(|p| {
                json!({"file": file(p), "row": p.row + 1, "problem": p.to_string(),
                       "column": p.column})
            })
            .collect();
        let of_nodes = (self.asked.nodes.as_ref()).filter(|_| summary.invalid_nodes == invalid);
        let read = of_nodes.map_or_else(
            || self.file.clone(),
            |nodes| printable(&nodes.display().to_string()),
        );
        let headline = format!("Cannot read {read}: {what}.");
        Message::new("InvalidInput", headline)
            .why(why)
            .key("problems", problems)
            .key("invalid_rows", invalid)
            .key("rows_checked", rows)
            .ways(
                [again("correct those rows")]
                    .into_iter()
                    .chain(skip)
                    .collect(),
            )
    }

    /// The keys that a document has of the rows `summary` that are not valid.
    fn rows(&self, message: Message, summary: &Summary) -> Message {
        let file = self.asked.path.display().to_string();
        let problems: Vec<Value> = (summary.problems.iter())
            .map(|p| {
                json!({"file": file, "line": p.line, "problem": p.to_string(),
                       "column": p.column, "excerpt": String::from_utf8_lossy(&p.excerpt)})
            })
            .collect();
        message
            .key("problems", problems)
            .key("invalid_rows", summary.invalid_rows)
            .key("rows_checked", summary.lines)
    }

    /// The rows `problems` as M-6 shows them: where each is and what is wrong, then its
    /// start, and an empty line.
    fn shown(&self, problems: &[Problem]) -> Vec<String> {
        let digits = |p: &Problem| p.line.to_string().len();
        let last = problems.iter().map(digits).max().unwrap_or(0);
        let row = |p: &Problem| {
            let what = printable(&p.to_string());
            let excerpt = printable(&String::from_utf8_lossy(&p.excerpt));
            [
                format!("{}:{:<last$}    {what}", self.file, p.line),
                // Four columns before it, and three for the mark of a cut in ASCII.
                format!("  {}", cut(&excerpt, WIDTH - 6)),
                String::new(),
            ]
        };
        problems.iter().flat_map(row).collect()
    }

    /// An input with invalid rows (M-6): each problem at its line, how many there are and
    /// how many lines were checked. Where every invalid row has an identifier that starts
    /// with a zero, the file is right and its identifiers are text.
    fn invalid_rows(&self, summary: &Summary) -> Message {
        let (invalid, zeros) = (summary.invalid_rows, summary.leading_zeros);
        if zeros.rows == invalid {
            let mut why: Vec<String> = (summary.problems.iter())
                .map(|p| format!("{}:{} {}", self.file, p.line, printable(&p.to_string())))
                .collect();
            let identifiers = counted(zeros.identifiers, "identifier", "identifiers");
            why.push(format!("{identifiers} in all."));
            let ways = (self.as_text(summary)).unwrap_or_else(|| again("correct those rows"));
            return self.rows(self.misfits().why(why).ways(vec![ways]), summary);
        }
        let mut why = self.shown(&summary.problems);
        let shown = u64::try_from(summary.problems.len()).unwrap_or(u64::MAX);
        if invalid > shown {
            why.extend([
                format!("and {} more", count(invalid - shown)),
                String::new(),
            ]);
        }
        why.push(format!(
            "The whole file was checked: {}, {} of them invalid.",
            counted(summary.lines, "line", "lines"),
            count(invalid)
        ));
        let (what, fix) = match invalid {
            1 => (
                "1 line is not a valid row".to_owned(),
                "correct that line".to_owned(),
            ),
            n => (
                format!("{} lines are not valid rows", count(n)),
                format!("correct those {} lines", count(n)),
            ),
        };
        // The column may be an end of the edges: no row is left out for it.
        let has_no_name = |p: &Problem| p.kind == ProblemKind::NoName;
        if let Some(layout) =
            (self.layout.as_ref()).filter(|_| summary.problems.iter().any(has_no_name))
        {
            let ends = [("source", layout.source), ("target", layout.target)]
                .map(|(name, at)| column_option(name, &(at + 1).to_string()).1);
            let note = format!(
                "if columns {} and {} have nodes",
                layout.source + 1,
                layout.target + 1
            );
            let ways = self
                .adding(&ends.join(" "), &note, |asked| {
                    asked.text.source = Some((layout.source + 1).to_string());
                    asked.text.target = Some((layout.target + 1).to_string());
                })
                .into_iter()
                .chain([place_ends()])
                .collect();
            return self.rows(self.cannot(what).why(why).ways(ways), summary);
        }
        let mut ways = vec![Way {
            note: self.forms(summary),
            ..again(&fix)
        }];
        // A first line with no row like it is a title, but where its words are those of a header.
        let has_ends = (self.layout.as_ref()).is_some_and(Layout::names_direction);
        let is_title = summary.rows == 0 && !has_ends;
        let table = is_title.then(|| self.below_first_line());
        let table = table.filter(|ways| !ways.is_empty());
        let table = table.unwrap_or_else(|| self.other_table(true));
        if !table.is_empty() {
            ways.splice(0..0, table);
        } else if neighbours(summary) {
            ways.push(Way::phrase(&format!("or, {NEIGHBOURS}"), ""));
        } else {
            ways.extend(self.other_reading(summary));
            // Where almost no row is valid, what is left is no table of edges.
            if summary.rows.saturating_mul(9) >= invalid {
                let rows = counted(invalid, "row", "rows");
                let what = if invalid == 1 { "it" } else { "them" };
                let note = format!("leave {what} out: the graph has {rows} fewer");
                ways.extend(self.skip(&note));
            }
        }
        self.rows(self.cannot(what).why(why).ways(ways), summary)
    }

    /// How a number and a time are written that this call reads, for the rows `summary` that
    /// have another form; empty for others.
    fn forms(&self, summary: &Summary) -> String {
        let has = |kind| summary.problems.iter().any(|p| p.kind == kind);
        let numbers = (self.layout.as_ref()).and_then(|layout| layout.numbers.as_ref());
        let comma = numbers.is_some_and(|numbers| numbers.decimal == Some(Decimal::Comma));
        let number = has(ProblemKind::NotANumber).then(|| {
            let one = if comma { "1,5" } else { "1.5" };
            format!("a number is read as {one}")
        });
        let text = &self.asked.text;
        let time = has(ProblemKind::NotATime).then(|| match (text.time_unit, text.time_format) {
            (_, Some(format)) => format!("a time is read as {format}"),
            (Some(_), None) => "a time is read as a number, 1764547200".to_owned(),
            (None, None) => "a time is read as 2026-12-27".to_owned(),
        });
        number
            .into_iter()
            .chain(time)
            .collect::<Vec<_>>()
            .join("; ")
    }

    /// The ways to read the rows `summary` otherwise, by what is wrong in those shown.
    fn other_reading(&self, summary: &Summary) -> Vec<Way> {
        let has = |kinds: &[ProblemKind]| summary.problems.iter().any(|p| kinds.contains(&p.kind));
        let mut ways = Vec::new();
        let no_integers = [
            ProblemKind::NotAnInteger,
            ProblemKind::TooLarge,
            ProblemKind::OutsideI64,
        ];
        if summary.leading_zeros.rows > 0 || has(&no_integers) {
            ways.extend(self.as_text(summary));
        } else if has(&[ProblemKind::LostDigits]) {
            let mut lost = summary
                .problems
                .iter()
                .filter(|p| p.kind == ProblemKind::LostDigits);
            let column = lost.find_map(|p| p.column.as_deref());
            ways.extend(column.map(as_integers));
        } else if has(&[ProblemKind::Negative]) {
            ways.extend(self.ids(IdType::Signed));
        }
        if has(&[ProblemKind::FractionOfTime]) {
            ways.extend(self.seconds());
        }
        ways.extend(self.other_form(summary));
        let times = [
            ProblemKind::NotATime,
            ProblemKind::FractionOfTime,
            ProblemKind::DateAmongNumbers,
            ProblemKind::NumberAmongDates,
            ProblemKind::TimeOutsideI64,
            ProblemKind::TimeOutOfRange,
        ];
        for (role, kinds) in [
            (Role::Weight, &[ProblemKind::NotANumber][..]),
            (Role::Time, &times),
        ] {
            let lines: Vec<&Problem> = (summary.problems.iter())
                .filter(|p| kinds.contains(&p.kind))
                .collect();
            let then = match lines[..] {
                [] => continue,
                [one] => format!("line {} is then a valid edge", one.line),
                _ => "those rows are then valid edges".to_owned(),
            };
            if let Some(way) = self.leave_out(&[role])
                && lines.iter().all(|p| p.row_without)
            {
                let [command, python] =
                    [way.command, way.python].map(|text| format!("or {text}: {then}"));
                ways.push(Way::new(&command, &python, ""));
            }
        }
        ways
    }

    /// The ways to read the numbers and the times of the rows `summary` in another form, which
    /// every one of those shown has.
    fn other_form(&self, summary: &Summary) -> Vec<Way> {
        let of = |kind| {
            let problems = summary.problems.iter().filter(move |p| p.kind == kind);
            let values = problems.map(|p| p.excerpt.get(p.span.clone()?));
            values.collect::<Option<Vec<&[u8]>>>().unwrap_or_default()
        };
        let mut ways = Vec::new();
        if let Some(number) = of(ProblemKind::Unclear)
            .first()
            .copied()
            .and_then(Unclear::of)
        {
            ways.extend(self.decimals(&number));
        }
        let numbers = of(ProblemKind::NotANumber);
        let marks: Vec<_> = numbers.iter().map(|number| Decimal::of(number)).collect();
        if let [Some(decimal), ..] = marks[..]
            && marks.iter().all(|mark| *mark == Some(decimal))
            && let Some(number) = Unclear::of(numbers[0])
        {
            let ways_of = self.decimals(&number).into_iter().zip(number.read_as);
            ways.extend(
                ways_of
                    .filter(|(_, (mark, _))| *mark == decimal)
                    .map(|(way, _)| way),
            );
        }
        let times = of(ProblemKind::NotATime);
        if let Some(first) = times.first() {
            let formats = TimeFormat::that_read(&times);
            ways.extend(self.formats(&String::from_utf8_lossy(first), &formats));
        }
        ways
    }

    /// A file that is no table of edges, `e`, by its `first` rows.
    fn no_table(&self, e: &TextError, first: &Summary) -> Message {
        let mut why = self.shown(&first.problems[..first.problems.len().min(1)]);
        why.pop();
        let table = self.other_table(false);
        let mut ways = vec![Way::phrase(AS_CSV, "")];
        if !table.is_empty() {
            ways = table;
        } else if neighbours(first) {
            ways = vec![Way::phrase(NEIGHBOURS, "")];
        } else {
            ways.extend(self.other_reading(first));
        }
        self.rows(self.cannot(e).why(why).ways(ways), first)
    }

    /// A file of a `format` that is not read: what reading it as edges would do, when it
    /// looks like them, and what to do with it.
    fn other_format(&self, format: Format, compression: Compression) -> Message {
        const SIZES: &str = "Its line of sizes would be read as an edge.";
        let path = self.asked.path.display().to_string();
        let converted = |program, plain| converted(&path, compression, program, plain);
        let mut why = None;
        let ways = match format {
            Format::Zip => vec!["unzip it, then read the file that it holds".to_owned()],
            Format::SevenZip | Format::Tar => {
                vec!["unpack it, then read the file that it holds".to_owned()]
            }
            Format::Bzip2 | Format::Xz => {
                let tool = if format == Format::Xz {
                    "unxz -c"
                } else {
                    "bunzip2 -c"
                };
                let other = "or compress it with gzip or zstd, which are read";
                vec![converted(tool, "< "), other.to_owned()]
            }
            Format::Utf16 => vec![converted("iconv -f UTF-16 -t UTF-8", "")],
            Format::CarriageReturns => vec![converted("tr '\\r' '\\n'", "< ")],
            Format::Gml | Format::GraphMl | Format::Gexf | Format::Json => {
                vec!["write it as CSV, one edge in each row".to_owned()]
            }
            Format::Dimacs => {
                why = Some(SIZES);
                vec!["write it as CSV, one edge in each row".to_owned()]
            }
            Format::MatrixMarket => {
                why = Some(SIZES);
                let lines = "remove the lines that start with % and the line of sizes after them";
                vec![lines.to_owned()]
            }
            // An Excel workbook, an SQLite database, an Arrow file, and other bytes.
            _ => vec![AS_CSV.to_owned()],
        };
        self.cannot(format)
            .why(why.into_iter().map(str::to_owned).collect())
            .key("reason", format.to_string())
            .ways(ways.iter().map(|way| Way::phrase(way, "")).collect())
    }

    /// Identifiers that do not fit their column.
    fn misfits(&self) -> Message {
        self.cannot("some identifiers do not fit their column")
    }

    /// Identifiers that do not fit the kind of the others, or that are longer than any kind
    /// takes: the first of them, and how many.
    fn invalid_keys(&self, keys: &InvalidKeys) -> Message {
        let most = u64::try_from(MAX_KEY_BYTES).unwrap_or(u64::MAX);
        let most = format!("longer than {} bytes", count(most));
        let mut why: Vec<String> = (keys.first.iter())
            .map(|k| {
                let key = printable(&k.key);
                match k.too_long {
                    true => format!("{} is {most}", cut(&format!("{key}…"), 40)),
                    false => format!(
                        "{} does not fit the kind of the other identifiers",
                        cut(&key, 80)
                    ),
                }
            })
            .collect();
        let identifiers = counted(keys.count, "identifier", "identifiers");
        why.push(format!("{identifiers} in all."));
        let (message, way) = match keys.too_long {
            0 => (self.misfits(), self.ids(IdType::String)),
            _ => (
                self.cannot(format!("some identifiers are {most}")),
                Some(again("shorten them")),
            ),
        };
        let skip = self.skip("leave out the rows that have them");
        message
            .why(why)
            .key("column", "source and target")
            .key("invalid_rows", keys.count)
            .ways(way.into_iter().chain(skip).collect())
    }

    /// The option that leaves out the rows that are not valid.
    fn skip(&self, note: &str) -> Option<Way> {
        self.adding("--skip-invalid", note, |asked| {
            asked.text.on_invalid = OnInvalid::Skip;
        })
    }

    /// Two stored columns of one `name`: a weight column named as one of the columns that
    /// `--duplicates sum` stores, or one name of the weight and of the time.
    fn column_clash(&self, name: &str) -> Message {
        let rename = Way::phrase("rename the column in the header", "");
        let two = (self.layout.as_ref()).is_some_and(|layout| layout.weight != layout.time);
        let leave = || {
            [Role::Weight, Role::Time]
                .into_iter()
                .filter_map(|role| self.leave_out(&[role]))
        };
        let (why, ways) = if ["edges", "first", "last"].contains(&name) {
            let events = self.adding(
                "--duplicates events",
                "keep each row as an event",
                |asked| {
                    asked.duplicates = Duplicates::Events;
                },
            );
            (
                "With --duplicates sum the graph stores edges, first and last; a weight column \
                 of one of these names would take the same name.",
                [rename].into_iter().chain(events).collect(),
            )
        } else if two {
            (
                "Two columns of the header have this name.",
                [rename].into_iter().chain(leave()).collect(),
            )
        } else {
            (
                "It is asked for as the weight and as the time.",
                leave().collect(),
            )
        };
        self.cannot(format!("two stored columns would be named {name}"))
            .why(vec![why.to_owned()])
            .key("column", name)
            .ways(ways)
    }

    /// A column `name` of a table of two types of node that is named as the column of the types.
    fn type_column(&self, e: &BuildError, name: &str) -> Message {
        let leave = [Role::Weight, Role::Time].into_iter();
        let leave = leave.filter_map(|role| self.leave_out(&[role]));
        let of = name.strip_suffix("_type").unwrap_or(name);
        self.cannot(e)
            .why(vec![format!(
                "In a graph with types of node, every table has {name} before {of}."
            )])
            .key("column", name)
            .ways(
                [Way::phrase("rename the column in the header", "")]
                    .into_iter()
                    .chain(leave)
                    .collect(),
            )
    }

    /// Columns of types that have more of them than the read takes.
    fn too_many_types(&self, e: &BuildError) -> Message {
        let rename = || {
            let what = "rename the two columns in the header, to read the nodes as one set";
            Way::phrase(what, "")
        };
        // Without the options the names of the header may say the same columns.
        let left = self.leave_out(&[Role::Types]).filter(|_| {
            self.changed_to(|asked| Role::Types.leave(&mut asked.text))
                .is_some_and(|(_, read)| read.layout.types.is_none())
        });
        self.cannot(e)
            .key("reason", e.to_string())
            .why(vec!["The table is read once for each type.".to_owned()])
            .ways(vec![left.unwrap_or_else(rename)])
    }

    /// An input that changed while it was read.
    fn changed(&self) -> Message {
        let headline = format!("{} changed while it was read.", self.file);
        let once = "once the file is complete";
        Message::new("InvalidInput", headline).ways(vec![Way::new(
            &format!("run the same command again {once}"),
            &format!("run the same call again {once}"),
            "",
        )])
    }
}

/// What a column beside the ends of an edge is read as.
#[derive(Clone, Copy, Debug)]
enum Role {
    Weight,
    Time,
    /// The types of the two ends.
    Types,
}

impl Role {
    /// Takes it out of `text`, with what belongs to it.
    fn leave(self, text: &mut TextOptions) {
        match self {
            Self::Weight => {
                text.weight = None;
                text.decimal = None;
            }
            Self::Time => {
                text.time = None;
                text.time_unit = None;
                text.time_format = None;
            }
            Self::Types => text.types = None,
        }
    }
}

/// Why a column of integers has decimals.
const MISSING: &str = "pandas writes a column of integers as decimals when one of them is missing.";

/// The way of a table whose ends are not known.
fn name_ends() -> Way {
    Way::new(
        "name the two columns of an edge with --source and --target",
        "name the two columns of an edge with source= and target=",
        "",
    )
}

/// The same where a name may be of another column.
fn place_ends() -> Way {
    Way::new(
        "give the places of the two columns of an edge with --source and --target",
        "give the places of the two columns of an edge with source= and target=",
        "",
    )
}

/// The way that writes `mark` in place of each arrow, as in `Anna Rossi -> Bruno Verdi`, and gives
/// the `options` of the table that this makes. Where the arrow `is_in_first_line`, this names no
/// column. The words are few, so that the options are on their line.
fn in_place_of_arrows(mark: u8, is_in_first_line: bool, options: Vec<(String, String)>) -> Way {
    let name = match mark {
        b'\t' => "a tab".to_owned(),
        _ => format!("'{}'", char::from(mark)),
    };
    let note = match mark {
        b' ' => "if no name has a blank",
        _ => "if only the two names are around it",
    };
    let header =
        [Surface::Python, Surface::Command].map(|surface| header_option(false, surface).to_owned());
    let header = is_in_first_line.then(|| header.into());
    let (python, command): (Vec<_>, Vec<_>) = header.into_iter().chain(options).unzip();
    let way = |options: String| format!("write {name} for each arrow: {options}");
    Way::new(&way(command.join(" ")), &way(python.join(", ")), note)
}

/// What is true of the columns at the places `at`, from 0: `column 2 has nodes`, `columns 2 and 3
/// have nodes`, or `score has nodes` where every one is `called` so. `None` for no column.
fn have(at: &[usize], called: impl Fn(usize) -> Option<String>, what: &str) -> Option<String> {
    let names: Option<Vec<_>> = at.iter().map(|&at| called(at)).collect();
    let [column, columns] = if names.is_some() {
        [""; 2]
    } else {
        ["column ", "columns "]
    };
    let names = names.unwrap_or_else(|| at.iter().map(|at| (at + 1).to_string()).collect());
    let (last, before) = names.split_last()?;
    Some(match before {
        [] => format!("{column}{last} has {what}"),
        _ => format!("{columns}{} and {last} have {what}", before.join(", ")),
    })
}

/// The way of a column of integers that a program wrote as decimals.
fn as_integers(column: &str) -> Way {
    let column = python_string(column);
    let cure = format!("df[{column}] = df[{column}].astype(\"Int64\")");
    Way::phrase(&cure, "in pandas, before it writes the file")
}

/// The way of a node that more than one column names.
#[must_use]
pub fn one_text_column() -> Way {
    Way::phrase(
        "join them into one text column first",
        "with DuckDB (chain || ':' || address) or Polars (pl.concat_str)",
    )
}

/// The `ways`, or `else_one` where there are none.
fn or(ways: Vec<Way>, else_one: Way) -> Vec<Way> {
    if ways.is_empty() {
        vec![else_one]
    } else {
        ways
    }
}

/// The way of a file whose rows are of different lengths.
const NEIGHBOURS: &str = "if each line is a node and its neighbours: write one edge in each row";

const AS_CSV: &str = "write the table as CSV, one edge in each row";

/// Whether each line of the text may be a node and its neighbours.
fn neighbours(summary: &Summary) -> bool {
    let other_length = |p: &Problem| matches!(p.kind, ProblemKind::FieldsNotFirst { .. });
    summary.problems.iter().any(other_length)
}

/// The way that leaves out options, as the command and as Python write them.
fn leave_out(command: &str, python: &str) -> Way {
    Way::new(
        &format!("leave out {command}"),
        &format!("leave out {python}"),
        "",
    )
}

/// The result of an operation could not be kept in its graph file `file`, for `why`, on
/// `surface` (§ 6.2).
#[must_use]
pub fn unkept(surface: Surface, file: &str, why: String) -> Warning {
    let (message, why, continuing) = match surface {
        Surface::Command => (
            format!("The result could not be kept in {file}."),
            why,
            "It is in the output, and is computed again next time.",
        ),
        Surface::Python => (
            format!("The result could not be kept in {file}: {why}."),
            String::new(),
            "It is returned, and is computed again next time.",
        ),
    };
    Warning {
        code: "read-only",
        message,
        why,
        continuing: continuing.to_owned(),
        ..Warning::default()
    }
}

/// The tolerance of `op`, when it has one: with 0 it runs all the iterations it was given.
#[must_use]
pub fn tolerance(op: &Call) -> Option<f64> {
    match op.args().value("tol") {
        Some(&Arg::Real(tol)) => Some(tol),
        _ => None,
    }
}

/// The warning of a result of `op` whose `facts` say that it did not converge, else `None`,
/// also for a tolerance of 0, which asks for a number of iterations and no more. It says
/// what that means, and the option with which this call converges. On the command line it is
/// the headline, why and the way; in Python the headline says all of it, on one line
/// (`docs/ux-contract.md` § 6.2).
pub fn not_converged<'a>(
    surface: Surface,
    op: &Call,
    facts: impl IntoIterator<Item = (&'a FactSpec, Fact)>,
) -> Option<Message> {
    let tol = tolerance(op);
    if tol == Some(0.0) {
        return None;
    }
    let facts: Vec<_> = facts.into_iter().collect();
    text::unsettled(facts.iter().copied(), tol)?;
    let ran = phrases(facts, tol).into_iter().next()?;
    let tol_name = match surface {
        Surface::Command => "--tol",
        Surface::Python => "tol",
    };
    let why = match tol {
        Some(tol) => format!(
            "The last iteration still changed the values by {tol_name} ({tol}) or more: they \
             are not the final ones."
        ),
        None => "The values are not the final ones.".to_owned(),
    };
    let mut why = vec![why];
    let mut ways = Vec::new();
    match settling(op, tol) {
        Some(Settling::With(way)) => ways.push(way),
        Some(Settling::Never) => {
            why.push("The tolerance is below what 64-bit numbers can reach here.".to_owned());
        }
        None => {}
    }
    let what = format!("{}: {ran}.", op.name());
    let message = match surface {
        Surface::Command => Message::new("ConvergenceWarning", what).why(why).ways(ways),
        Surface::Python => {
            let ways =
                (ways.iter()).map(|way| format!(" Ways forward: {} ({}).", way.python, way.note));
            let text = format!("{what} {}{}", why.join(" "), ways.collect::<String>());
            Message::new("ConvergenceWarning", text)
        }
    };
    Some(message)
}

/// How a call that did not settle does.
enum Settling {
    /// With these options.
    With(Way),
    /// With none: its tolerance is within the rounding of 64 bits.
    Never,
}

/// The options with which `op`, which did not settle within `tol`, does: as many iterations
/// as are enough by the parameter that its iteration contracts by ([`Param::contraction`]);
/// that parameter's default where no number is; and the default of a parameter that has its
/// lighter value, as a state of 32 bits, whose rounding can move the values for ever. `None`
/// for an operation that contracts by none: nothing is known of it.
///
/// [`Param::contraction`]: everygraph_kernels::operation::Param::contraction
fn settling(op: &Call, tol: Option<f64>) -> Option<Settling> {
    let tol = tol?;
    let params = op.entry().params;
    let param = params.iter().find(|p| p.contraction)?;
    let (&Arg::Real(by), Some(Literal::Real(default)), &Arg::Count(had)) = (
        op.args().value(param.name)?,
        param.default,
        op.args().value("max_iter")?,
    ) else {
        return None;
    };
    // The least k with 2 by^(k - 1) below the tolerance, rounded up to two digits.
    let enough = |by: f64| {
        if by >= 1.0 || 4.0 * f64::EPSILON / (1.0 - by) >= tol {
            return None;
        }
        let least = 2.0 + (ln(tol / 2.0) / ln(by)).max(0.0).floor();
        let mut unit = 1.0;
        while least / unit >= 100.0 {
            unit *= 10.0;
        }
        let n = (least / unit).ceil() * unit;
        (n <= f64::from(u32::MAX)).then_some(n)
    };
    let mut options = Vec::new();
    let (n, note) = match enough(by) {
        Some(n) => (n, "enough for this tolerance"),
        None => {
            let Some(n) = enough(default) else {
                return Some(Settling::Never);
            };
            options.push((param.name, default.to_string()));
            (n, "the default: the values always settle")
        }
    };
    for p in params {
        let lighter = p.lighter.map(|(lighter, _)| Arg::from(lighter));
        if lighter.is_some() && lighter.as_ref() == op.args().value(p.name) {
            let value = p.text(&Arg::from(p.default?))?;
            options.push((p.name, value));
        }
    }
    if n > f64::from(had) {
        options.push(("max_iter", n.to_string()));
    }
    let (command, python): (Vec<_>, Vec<_>) = options
        .iter()
        .map(|(name, value)| {
            let python = match value.parse::<f64>() {
                Ok(_) => format!("{name}={value}"),
                Err(_) => format!("{name}={}", python_string(value)),
            };
            (format!("--{} {value}", name.replace('_', "-")), python)
        })
        .unzip();
    let way = Way::new(&command.join(" "), &python.join(", "), note);
    (!options.is_empty()).then_some(Settling::With(way))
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

/// `film 1`, with its article.
fn one_of(of_type: &str, node: &str) -> String {
    let article = if of_type.starts_with(['a', 'e', 'i', 'o', 'A', 'E', 'I', 'O']) {
        "an"
    } else {
        "a"
    };
    format!("{article} {of_type} {}", printable(node))
}

/// The identifier `node`, that names a node of each of `types` in `graph`: `ways` give the type.
#[must_use]
pub fn several_nodes(node: &str, types: &[String], graph: &str, ways: Vec<Way>) -> Message {
    let each: Vec<String> = types.iter().map(|of_type| one_of(of_type, node)).collect();
    let headline = format!("{graph} has {}.", listed(&each));
    (Message::new("UsageError", headline))
        .key("node", node)
        .key("node_types", types)
        .ways(ways)
}

/// The identifier `node`, on `line` of the file `file`, that names a node of each of `types` in
/// `graph`.
#[must_use]
pub fn several_in_file(
    node: &str,
    (file, line): (&str, u64),
    graph: &str,
    types: &[String],
) -> Message {
    let each: Vec<String> = types.iter().map(|of_type| one_of(of_type, node)).collect();
    let headline = format!(
        "{graph} has {}, on line {} of {file}.",
        listed(&each),
        count(line)
    );
    let way = format!(
        "write its type before it, as {}:{}",
        types[0],
        printable(node)
    );
    (Message::new("UsageError", headline))
        .key("node", node)
        .key("node_types", types)
        .ways(vec![
            Way::phrase(&way, ""),
            Way::phrase("give a table with the columns node_type and node", ""),
        ])
}

/// A column `by` that the result of `operation` does not have, or whose values have no order:
/// its rows are ranked by one of `columns`.
#[must_use]
pub fn no_order(operation: &str, by: &str, columns: &[&str]) -> Message {
    let what = format!("{operation} has no column {} to rank by.", printable(by));
    let ways = columns.split_first().map(|(first, others)| {
        let note = match others {
            [] => String::new(),
            others => format!("or {}", others.join(", ")),
        };
        Way::new(
            &format!("--by {first}"),
            &format!("by={}", python_string(first)),
            &note,
        )
    });
    Message::new("UsageError", what).ways(ways.into_iter().collect())
}

/// The types of a graph that a refusal gives an option for.
const TYPES_SHOWN: usize = 8;

/// The refusal of `--node-type` with the type `asked`: `types` are those of the graph, and `None` where
/// a row of the result is no node.
#[must_use]
pub fn no_node_type(asked: &str, types: Option<&[&str]>) -> Message {
    let asked = printable(asked);
    let (what, ways) = match types {
        None => (
            "The rows of this result are no nodes, and have no type.".to_owned(),
            vec![Way::new(
                &format!("leave out {}", option("node-type", &asked)),
                &format!("leave out node_type={}", python_string(&asked)),
                "",
            )],
        ),
        Some([]) => (
            "This graph has no types of node.".to_owned(),
            vec![Way::new(
                &format!(
                    "read its table again with {}",
                    option("node-types", "NAME,NAME")
                ),
                "read its table again with node_types=(NAME, NAME)",
                "",
            )],
        ),
        Some(types) => (
            format!("This graph has no type of node {asked}."),
            (types.iter().take(TYPES_SHOWN))
                .map(|name| {
                    let python = format!("node_type={}", python_string(name));
                    Way::new(&option("node-type", name), &python, "")
                })
                .collect(),
        ),
    };
    Message::new("UsageError", what).ways(ways)
}

/// What an identifier of a file with `\\`, `\t`, `\n` or `\r` in it is, where the file is read by
/// the other rule.
#[derive(Clone, Debug)]
pub struct OtherName {
    /// The name.
    pub name: String,
    /// Whether that is as it is written, since the file is read as a piped table, whose escapes are
    /// turned back.
    pub is_as_written: bool,
}

/// What the escapes of a piped table are.
const ESCAPES: &str = "A table that a pipe gets has \\\\ for a backslash, and \\t, \\n and \\r for a tab \
                       and the ends of a line.";

/// The way that names each node as it is.
fn a_table_as_csv() -> Way {
    Way::phrase(
        "give a CSV table, as --out FILE.csv writes it: a name is there as it is",
        "",
    )
}

/// An identifier on `line` of the file `file` that may be two nodes of `graph`, `node` and
/// `other`: nothing says whether its backslashes are escapes.
#[must_use]
pub fn two_names_in_file(
    node: &str,
    other: &OtherName,
    (file, line): (&str, u64),
    graph: &str,
) -> Message {
    let (written, turned) = match other.is_as_written {
        true => (&*other.name, node),
        false => (node, &*other.name),
    };
    let [written, turned] = [written, turned].map(printable);
    let headline = format!(
        "{written}, on line {} of {file}, may be two nodes of {graph}: {written} and {turned}.",
        count(line)
    );
    Message::new("InvalidInput", headline)
        .key("node", node)
        .why(vec![ESCAPES.to_owned()])
        .ways(vec![a_table_as_csv()])
}

/// Identifiers of the file `file` that are not nodes of `graph`: `unknown` of the `given`
/// there, the first of them `node`, on `line`, with what it is by the other rule.
#[must_use]
pub fn unknown_in_file(
    (node, other): (&str, Option<&OtherName>),
    (file, line): (&str, u64),
    graph: &str,
    (unknown, given): (u64, u64),
) -> Message {
    let (first, line) = (printable(node), count(line));
    let message = if unknown == 1 {
        let headline = format!("{first}, on line {line} of {file}, is not in {graph}.");
        Message::new("UnknownNode", headline)
    } else {
        let headline = format!(
            "{} of the {} identifiers in {file} are not in {graph}.",
            count(unknown),
            count(given)
        );
        let first = format!("The first is {first}, on line {line}.");
        Message::new("UnknownNode", headline).why(vec![first])
    };
    let check = Way::phrase(
        "check the identifiers: they are matched as the input wrote them",
        "",
    );
    let message = message.key("node", node);
    match other {
        Some(OtherName {
            name,
            is_as_written,
        }) => {
            let read = if *is_as_written {
                format!("The file has it as {}.", printable(name))
            } else {
                format!("With its escapes turned back it is {}.", printable(name))
            };
            let why = [message.why.clone(), vec![read, ESCAPES.to_owned()]].concat();
            message.why(why).ways(vec![check, a_table_as_csv()])
        }
        None => message.ways(vec![check]),
    }
}

/// The folder or the pattern `path` has no Parquet file.
#[must_use]
pub fn no_files(path: &Path) -> Message {
    let name = path.display().to_string();
    let shown = printable(&name);
    let (message, reason, way) = if path.is_dir() {
        (
            format!("Cannot read {shown}: it has no Parquet file."),
            "it has no Parquet file",
            "give a folder of .parquet files, or the path of one file",
        )
    } else {
        (
            format!("No file matches {shown}."),
            "no file matches the pattern",
            "check the pattern: * and ? are of one name, and ** is folders at any depth",
        )
    };
    Message::new("InvalidInput", message)
        .key("path", name)
        .key("reason", reason)
        .ways(vec![Way::phrase(way, "")])
}

/// A table of nodes, `nodes`, of which itself or the edges are a text.
#[must_use]
pub fn nodes_of_text(nodes: &Path) -> Message {
    let nodes = nodes.display().to_string();
    let headline = format!("Cannot read {} as a table of nodes.", printable(&nodes));
    let reason = "a table of nodes and its edges are both read from Parquet";
    Message::new("InvalidInput", headline)
        .why(vec![
            "A table of nodes and its edges are both read from Parquet.".to_owned(),
        ])
        .key("path", nodes)
        .key("reason", reason)
        .ways(vec![Way::phrase(
            "write the two as Parquet, with DuckDB or pandas",
            "",
        )])
}

/// An export of `graph`, read from `input`, with `count` names that are not UTF-8, the `first`
/// of them among them: no format of a table holds them.
#[must_use]
pub fn names_not_utf8(graph: &str, input: &str, first: &[u8], count: u64) -> Message {
    let first = cut(&first.escape_ascii().to_string(), 40);
    let nodes = counted(count, "node has", "nodes have");
    let reason = format!(
        "{nodes} a name that is not UTF-8, the first {first}. A table holds text in UTF-8, \
         and two such names could become one"
    );
    let convert = format!("convert {input} to UTF-8, then read it again");
    let way = Way::phrase(&convert, "");
    super::unsupported(Surface::Command, "export", graph, &reason, vec![way])
}

/// A CSV export of `graph`, with `count` names that hold a NUL byte, the `first` of them among
/// them: an ingest takes the file for no text.
#[must_use]
pub fn names_with_nul(graph: &str, first: &[u8], count: u64) -> Message {
    let first = cut(&first.escape_ascii().to_string(), 40);
    let nodes = counted(count, "node has", "nodes have");
    let reason = format!(
        "{nodes} a name with a NUL byte, the first {first}. A file with such a byte is not \
         read as text"
    );
    let way = Way::new("--out FILE.parquet", "", "a format that holds such a name");
    super::unsupported(Surface::Command, "export", graph, &reason, vec![way])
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
    Message::new("EverygraphError", what).ways(vec![report()])
}

/// The way forward from a defect of ours.
pub(super) fn report() -> Way {
    Way::phrase(
        "report it at https://github.com/everygraph-org/everygraph/issues",
        "",
    )
}
