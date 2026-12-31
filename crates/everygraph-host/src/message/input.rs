// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The messages of files and inputs: an output in the way, a damaged graph file,
//! invalid rows and identifiers, columns, and a job that is busy.

use std::fmt::Display;
use std::io;
use std::path::Path;

use everygraph_core::ReadError;
use everygraph_core::math::ln;
use everygraph_format::container::{ContainerError, FormatVersion, Input};
use everygraph_ingest::build::{BuildError, Duplicates};
use everygraph_ingest::ids::{DictionaryError, InvalidKeys, MAX_KEY_BYTES, as_text, shown};
use everygraph_ingest::parquet::{self, ParquetError};
use everygraph_ingest::text::{
    self as file, ColumnNames, Compression, Decimal, Delimiter, Failed, FirstLine, Format, Header,
    IdType, Layout, NameTwice, OnInvalid, Open, Problem, ProblemKind, Question, Summary, TextError,
    TextOptions, TimeFormat, TimeUnit, Top, Unclear, UnknownColumn, integer_of,
};
use everygraph_kernels::operation::{Call, Entry, Literal, Param, Type, Value as Arg};
use everygraph_kernels::result::{Fact, FactSpec};
use serde_json::{Value, json};

use super::engine::apart;
use super::{Message, Warning, Way, tables};
use crate::build::{Asked, Settled, column_option, others, settled, text_option, unit_option};
use crate::render::Surface;
use crate::table::escaped;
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
    let formats = (&file as &dyn Display, &reads as &dyn Display);
    other_version(path, file.is_before(reads), formats, again)
}

/// The file at `path` that another version of Everygraph wrote, an earlier one if `before`: the
/// format that it has and the one that this version reads, and the way to build it again.
pub(super) fn other_version(
    path: &str,
    before: bool,
    (file, reads): (&dyn Display, &dyn Display),
    again: Way,
) -> Message {
    let (writer, ways) = if before {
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

/// The option for the column at `at`, from 0, of `names`: its name, else its place from 1.
fn column_at(names: &ColumnNames, at: usize) -> String {
    (names.get(at)).map_or_else(|| (at + 1).to_string(), str::to_owned)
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
    /// The rows of the whole file, where it was read to its end and refused for them.
    rows: Option<&'a Summary>,
}

/// A call that a way forward asks for.
struct Changed {
    asked: Asked,
    /// Of the first rows, those that are valid and those that are not, where it leaves these out and
    /// the call before did not.
    left_out: Option<[u64; 2]>,
}

impl<'a> Read<'a> {
    fn of(asked: &'a Asked, budget: u64, e: &'a BuildError) -> Self {
        let settled = match e {
            BuildError::Text(TextError::NotATable { .. } | TextError::Format(..)) => None,
            BuildError::Text(e) => Settled::of(e).or_else(|| settled(asked, budget)),
            _ => settled(asked, budget),
        };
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
            rows: match e {
                BuildError::Text(TextError::InvalidRows(rows)) => Some(rows),
                _ => None,
            },
        }
    }

    /// The call that was made, `change`d: what a way forward asks for. It leaves out the rows that are
    /// not valid then, where these are fewer than before. `None` where it is no way: it is the same
    /// call; the file is then refused from its first lines, or for what an end may be, or has no row
    /// that is valid, or no more of them; or other columns are its source and its target, or its header
    /// is a row or a row its header and it does not ask for that, so that the graph is another.
    fn changed_to(&self, change: impl FnOnce(&mut Asked)) -> Option<Changed> {
        let mut asked = self.asked.clone();
        change(&mut asked);
        let is_same = asked == *self.asked;
        let then = settled(&asked, self.budget).filter(|then| !is_same && then.has_edge())?;
        let asks_header = asked.text.header != self.asked.text.header;
        let table = |l: &Layout| (l.source, l.target, asks_header || l.header.is_some());
        let same = (self.layout.as_ref()).is_none_or(|layout| table(layout) == table(&then.layout));
        let is_fewer = || self.invalid.is_none_or(|before| then.invalid() < before);
        if !same || then.invalid() > 0 && !is_fewer() {
            return None;
        }
        let skips = then.invalid() > 0 && asked.text.on_invalid == OnInvalid::Refuse;
        if skips {
            asked.text.on_invalid = OnInvalid::Skip;
        }
        Some(Changed {
            asked,
            left_out: then.first_rows.filter(|_| skips),
        })
    }

    /// The rows of the whole file that are valid as `asked`, and those that are not, where some are not
    /// and were counted: those but for what it changes.
    fn whole(&self, asked: &Asked) -> Option<[u64; 2]> {
        let rows = self.rows?;
        let [before, then] = [&self.asked.text, &asked.text];
        let of = &rows.but_for;
        let more = if before.ids != then.ids {
            match then.ids {
                IdType::String => of.text,
                _ => of.signed,
            }
        } else if before.decimal != then.decimal {
            of.weight
        } else if before.one_set != then.one_set {
            of.types
        } else {
            of.time
        };
        let invalid = rows.invalid_rows - more;
        (invalid > 0).then_some([rows.rows + more, invalid])
    }

    /// The way that adds the option `command` to a command, whose call is `change`d.
    fn adding(&self, command: &str, note: &str, change: impl FnOnce(&mut Asked)) -> Option<Way> {
        let Changed {
            mut asked,
            left_out,
        } = self.changed_to(change)?;
        let whole = self.whole(&asked).map(|rows| tables::left_out(rows, "the"));
        let left_out = whole.or_else(|| left_out.map(|rows| tables::left_out(rows, "the first")));
        let Some(left_out) = left_out else {
            return Some(Way::new(command, &asked.again(), note));
        };
        let skip = match self.asked.text.on_invalid {
            OnInvalid::Refuse => " --skip-invalid",
            OnInvalid::Skip => "",
        };
        asked.text.on_invalid = OnInvalid::Skip;
        let note = format!("{note}; {left_out}");
        Some(Way::new(&format!("{command}{skip}"), &asked.again(), &note))
    }

    /// The way that reads the values of a column in another form, by the option `name` with
    /// `value`.
    fn in_form(
        &self,
        (name, value): (&str, &str),
        note: &str,
        change: impl FnOnce(&mut Asked),
    ) -> Option<Way> {
        let (_, command) = text_option(name, value);
        self.adding(&command, note, change)
    }

    /// The way of the `call`, where the `note` holds.
    fn calling(&self, call: &file::Call, note: &str) -> Option<Way> {
        self.changed_to(|asked| asked.text = call.on(&asked.text))
            .filter(|then| then.left_out.is_none())?;
        Some(tables::way(self.asked, call, note))
    }

    /// The readings of a file in Parquet, whose names and types give them, that have an edge in its first
    /// rows; each leaves out the rows that are not valid there, and says it, as those of a text do.
    fn with_rows(&self, readings: &[file::Reading]) -> Vec<file::Reading> {
        let with = |reading: &file::Reading| {
            let mut asked = self.asked.clone();
            asked.text = reading.call.on(&asked.text);
            let then = settled(&asked, self.budget).filter(Settled::has_edge)?;
            let mut reading = reading.clone();
            if let Some([valid, invalid]) = then.first_rows.filter(|rows| rows[1] > 0) {
                reading.call.skip_invalid = asked.text.on_invalid == OnInvalid::Refuse;
                reading.leaves_out = Some([valid, invalid]);
            }
            Some(reading)
        };
        readings.iter().filter_map(with).collect()
    }

    /// The ways of the other tables that a text may be, where it `failed` as it was asked for.
    fn others(&self, failed: Failed) -> Vec<Way> {
        let found = others(self.asked, self.budget, failed);
        let edits = tables::edits(self.asked, &found.edits);
        let readings = tables::ways(self.asked, &found.readings, &ColumnNames::default());
        let more = (found.more > 0).then(|| tables::name_ends(found.more));
        edits.chain(readings).chain(more).collect()
    }

    /// The tables that a file may be, by the question that it leaves `open`.
    fn open(&self, e: &dyn Display, open: &Open, is_text: bool) -> Message {
        let mut open = open.clone();
        if !is_text {
            open.readings = self.with_rows(&open.readings);
        }
        let mut ways = tables::of_open(self.asked, &open, is_text);
        let mut message = self.cannot(e).key("reason", e.to_string());
        let mut why = Vec::new();
        match &open.question {
            Question::End { column, .. } => {
                message = message.key("column", column.as_str());
                why.push(
                    "No name says the ends, and the first two columns are not surely those."
                        .to_owned(),
                );
            }
            // `0: 1 2 3`
            Question::Separator(marks) if marks.contains(&Delimiter::Byte(b':')) => {
                ways.insert(0, Way::phrase(NEIGHBOURS, ""));
            }
            _ => {}
        }
        let is_guess = |top: &Top| top.is_header && top.known == FirstLine::Guessed;
        if let Some(top) = open.top.filter(is_guess) {
            why.push(format!(
                "Line {} was taken for the names of the columns, and nothing in it says so.",
                top.line
            ));
        }
        message.why(why).ways(ways)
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
        self.changed_to(change)
            .filter(|then| then.left_out.is_none())?;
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

    /// The way that reads the nodes as one set, whatever says their types: in place of the options
    /// that name the columns of these.
    fn as_one_set(&self) -> Option<Way> {
        let columns = (self.asked.text.types.iter().flatten()).zip(["source-type", "target-type"]);
        let columns: Vec<_> = columns.map(|(column, name)| option(name, column)).collect();
        let command = match columns.is_empty() {
            true => "--no-types".to_owned(),
            false => format!("--no-types in place of {}", columns.join(" and ")),
        };
        let note = "one set: a name that two types have is then one node";
        self.adding(&command, note, |asked| {
            asked.text.types = None;
            asked.text.one_set = true;
        })
    }

    /// The same where a type is what is wrong in one of the columns `found`.
    fn without_types(&self, mut found: impl Iterator<Item = &'a str>) -> Option<Way> {
        let layout = self.layout.as_ref()?;
        let types = layout.types?.map(|at| layout.column_name(at));
        found
            .any(|column| types.iter().any(|of| of == column))
            .then(|| self.as_one_set())
            .flatten()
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
            TextError::Open(open) => self.open(e, open, true),
            TextError::InBrackets {
                line,
                row,
                readings,
            } => {
                let by_blanks = tables::ways(self.asked, readings, &ColumnNames::default());
                let shown = format!("{}:{line} is {}.", self.file, cut(&printable(row), 60));
                let ways = by_blanks.into_iter().chain([
                    Way::phrase("take the brackets off, one edge in each line: 1,2", ""),
                    Way::phrase(
                        "put a name that has a comma or a blank in quotes: \"Boston (MA, USA)\"",
                        "",
                    ),
                ]);
                (self.cannot(e).key("reason", e.to_string()))
                    .why(vec![shown])
                    .ways(ways.collect())
            }
            TextError::UnitOfDates { column } => {
                let unit = self.asked.text.time_unit.map(unit_option);
                let left = unit.map(|(python, command)| leave_out(&command, &python));
                self.cannot(e)
                    .key("column", column.as_str())
                    .ways(left.into_iter().collect())
            }
            TextError::UnknownColumn(unknown) => self.unknown(unknown, "The header has"),
            TextError::NameTwice(twice) => self.name_twice(twice),
            TextError::NoHeader { name } => {
                let mut ways = self.others(Failed::First);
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
                    1 => self.others(Failed::First),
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
                let called = |at| crossed.names.get(at).map(printable);
                let when = |what: &str| {
                    let has = have(&[at], called, what).filter(|_| by_chance);
                    has.map(|has| format!("if {has}")).unwrap_or_default()
                };
                let way = crossed.right.clone().and_then(|types| {
                    let call = file::Call {
                        node_types: Some(types),
                        ..file::Call::default()
                    };
                    self.calling(&call, &when(&format!("no {nodes}")))
                });
                let other = || Way::phrase("name the types as no other column", "");
                let ends = || crossed.ends.map(|at| column_at(&crossed.names, at));
                let as_given = by_chance
                    .then(|| self.calling(&tables::with_ends(ends()), &when(&nodes)))
                    .flatten();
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
                let ways = self.others(Failed::First);
                self.cannot(e)
                    .key("reason", e.to_string())
                    .ways(or(ways, way.unwrap_or_else(|| name_ends(""))))
            }
            e => {
                (self.cannot(e).key("reason", e.to_string())).ways(vec![again("correct the file")])
            }
        }
    }

    /// No column has the name that was asked for: the first of those that there `are`.
    fn unknown(&self, unknown: &UnknownColumn, are: &str) -> Message {
        let UnknownColumn {
            name, is_several, ..
        } = unknown;
        if *is_several {
            return self.key_of_columns(name);
        }
        let ways = self.others(Failed::First);
        let one = Way::phrase("name one of them, or give its position, from 1", "");
        self.cannot(unknown)
            .why(vec![names_of(unknown, are)])
            .key("column", name.as_str())
            .ways(or(ways, one))
    }

    /// More than one column has the name of one that is read: the way is the position of each that
    /// gives a graph.
    fn name_twice(&self, twice: &NameTwice) -> Message {
        const WHICH: [&str; 3] = ["the first of them", "the second", "the third"];
        let positions: Vec<String> = twice.positions.iter().map(usize::to_string).collect();
        let own = positions.len() - twice.folders.len();
        let folders = twice
            .folders
            .iter()
            .map(|folder| format!("the folder {}", printable(folder)));
        let folders: Vec<String> = folders.collect();
        let which = match own {
            1 => ["the column of the file"].iter(),
            _ => WHICH[..own].iter(),
        };
        let which = which.copied().chain(folders.iter().map(String::as_str));
        let ways = twice
            .positions
            .iter()
            .zip(which)
            .filter_map(|(&position, which)| {
                let option = twice.option_at(position)?;
                let (_, command) = column_option(option, &position.to_string());
                self.adding(&command, which, |asked| ask_for(asked, option, position))
            });
        // The position may be one of more options that the call needs.
        let can_ask = (twice.positions.iter()).any(|&at| twice.option_at(at).is_some());
        let naming = match can_ask {
            true => "give each of them a name of its own, or ask for every column by its position",
            false => "give each of them a name of its own",
        };
        let ways = or(ways.collect(), Way::phrase(naming, ""));
        let more = twice.columns - positions.len();
        let more = (more > 0).then(|| format!("{} more", count(more as u64)));
        let columns = positions[..own].iter().cloned();
        let places = listed(&columns.chain(folders).chain(more).collect::<Vec<_>>());
        let places = match own {
            0 => places.replacen("the", "The", 1),
            1 => format!("Column {places}"),
            _ => format!("Columns {places}"),
        };
        self.cannot(twice)
            .key("column", twice.name.as_str())
            .why(vec![format!("{places} have that name.")])
            .ways(ways)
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
            ParquetError::Open(open) => return self.open(e, open, false),
            ParquetError::NoColumnLeft(columns) => TextError::NoColumnLeft(*columns),
            ParquetError::SameColumn(name) => TextError::SameColumn(name.clone()),
            ParquetError::OfNodes(column) => TextError::OfNodes(column.clone()),
            ParquetError::CrossedType(crossed) => TextError::CrossedType(crossed.clone()),
            ParquetError::UnitOfDates(column) => TextError::UnitOfDates {
                column: column.clone(),
            },
            ParquetError::UnknownColumn(unknown) => {
                return self.unknown(unknown, "Its columns are");
            }
            ParquetError::NameTwice(twice) => TextError::NameTwice(twice.clone()),
            _ => return self.of_parquet(e),
        };
        self.text(&same)
    }

    /// What only a file in Parquet says.
    fn of_parquet(&self, e: &ParquetError) -> Message {
        let again = Way::phrase("write it again, with DuckDB, pandas or Polars", "");
        let ways =
            match e {
                ParquetError::NotAsFirst(unknown) => {
                    return (self.cannot(e).key("column", unknown.name.as_str()))
                        .why(vec![names_of(unknown, "Its columns are")])
                        .ways(vec![one_name()]);
                }
                ParquetError::OtherName {
                    position,
                    first,
                    option,
                    others,
                    ..
                } => {
                    let named = match first.trim() {
                        "" => "without a name".to_owned(),
                        _ => format!("named {}", cut(&printable(first), 40)),
                    };
                    let note = format!("another column {named}, in all the files");
                    let other = |&at: &usize| {
                        let (_, command) = column_option(option, &at.to_string());
                        self.adding(&command, &note, |asked| ask_for(asked, option, at))
                    };
                    let others = others.iter().filter_map(other);
                    return (self.cannot(e).key("column", format!("column {position}")))
                        .ways(others.chain([one_name()]).collect());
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
                    .chain(self.as_one_set())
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
        // Where no edge is valid, no graph is left.
        let skip = (summary.rows > 0)
            .then(|| self.skip(&format!("leave {them} out: the graph has {fewer} fewer")));
        let columns = summary.problems.iter().map(|p| p.column.as_str());
        let one_set = self.without_types(columns);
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
                    .chain(one_set)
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
            let mut ways = self.others(Failed::LateValue);
            if ways.is_empty() {
                let ends = [layout.source, layout.target];
                let call = tables::with_ends(ends.map(|at| (at + 1).to_string()));
                let note = format!("if columns {} and {} have nodes", ends[0] + 1, ends[1] + 1);
                ways.extend(self.calling(&call, &note));
            }
            ways.push(place_ends(""));
            return self.rows(self.cannot(what).why(why).ways(ways), summary);
        }
        let mut ways = vec![Way {
            note: self.forms(summary),
            ..again(&fix)
        }];
        // A first line with no row like it is a title, but where its words are those of a header.
        let has_ends = (self.layout.as_ref()).is_some_and(Layout::names_direction);
        let is_title = summary.rows == 0 && !has_ends;
        let table = self.others(if is_title {
            Failed::EveryRow
        } else {
            Failed::Rows
        });
        let has_table = !table.is_empty();
        ways.splice(0..0, table);
        if self.neighbours(summary, has_table) {
            ways.push(Way::phrase(&format!("or, {NEIGHBOURS}"), ""));
        } else if !has_table {
            ways.extend(self.other_reading(summary));
            // Where almost no row is valid, what is left is no table of edges, but where the others
            // are rows of it without a value.
            let is_table = summary.rows.saturating_mul(9) >= invalid
                || (summary.problems.iter()).all(|p| p.kind == ProblemKind::NoValue);
            if summary.rows > 0 && is_table {
                let rows = counted(invalid, "row", "rows");
                let what = if invalid == 1 { "it" } else { "them" };
                let note = format!("leave {what} out: the graph has {rows} fewer");
                ways.push(self.skip(&note));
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
        let of_none = |p: &Problem| p.kind == ProblemKind::NoValue;
        if let Some(problem) = summary.problems.iter().find(|p| of_none(p)) {
            let value = problem
                .span
                .clone()
                .and_then(|span| problem.excerpt.get(span));
            let value = String::from_utf8_lossy(value.unwrap_or(b"such a word"));
            let note = format!("read them as text: {value} is then a node");
            match self.ids_with(IdType::String, &note) {
                Some(way) => ways.push(way),
                // The first line, a guess, is then the other of the two.
                None => ways.extend([true, false].iter().filter_map(|&is_header| {
                    let (option, header, what) = match is_header {
                        true => ("yes", Header::Present, "names the columns"),
                        false => ("no", Header::Absent, "is an edge"),
                    };
                    let option = format!("--header {option} --ids string");
                    let note = format!("if the first line {what}: {note}");
                    self.adding(&option, &note, |asked| {
                        asked.text.header = header;
                        asked.text.ids = IdType::String;
                    })
                })),
            }
        } else if summary.leading_zeros.rows > 0 || has(&no_integers) {
            ways.extend(self.as_text(summary));
        } else if has(&[ProblemKind::LostDigits]) {
            let mut lost = summary
                .problems
                .iter()
                .filter(|p| p.kind == ProblemKind::LostDigits);
            let column = lost.find_map(|p| p.column.as_deref());
            ways.extend(column.map(as_integers));
        } else if has(&[ProblemKind::Negative]) {
            // As integers `01` and `1` of the other type would be one node.
            let ids = self.layout.iter().flat_map(|layout| &layout.ids);
            ways.extend(match ids.clone().any(|ids| ids.read == IdType::String) {
                true => self.as_text(summary),
                false => self.ids(IdType::Signed),
            });
        }
        if has(&[ProblemKind::FractionOfTime]) {
            ways.extend(self.seconds());
        }
        let columns = summary.problems.iter().filter_map(|p| p.column.as_deref());
        ways.extend(self.without_types(columns));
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

    /// Whether each line of the text may be a node and its neighbours: where it `has_table` below its
    /// first line, only if this surely is a row.
    fn neighbours(&self, summary: &Summary, has_table: bool) -> bool {
        let is_row =
            |layout: &Layout| layout.header.is_none() && layout.first_line == FirstLine::Sure;
        let other_length = |p: &Problem| matches!(p.kind, ProblemKind::FieldsNotFirst { .. });
        summary.problems.iter().any(other_length)
            && (!has_table || self.layout.as_ref().is_some_and(is_row))
    }

    /// A file that is no table of edges, `e`, by its `first` rows.
    fn no_table(&self, e: &TextError, first: &Summary) -> Message {
        let mut why = self.shown(&first.problems[..first.problems.len().min(1)]);
        why.pop();
        let table = self.others(Failed::First);
        let has_table = !table.is_empty();
        let mut ways = table;
        if self.neighbours(first, has_table) {
            let or = if has_table { "or, " } else { "" };
            ways.push(Way::phrase(&format!("{or}{NEIGHBOURS}"), ""));
        } else if !has_table {
            ways.push(Way::phrase(AS_CSV, ""));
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
        if format == Format::Graph && compression == Compression::None {
            let open = format!("eg.open({})", python_string(&path));
            let way = Way::new(
                &command("info", &path, &[]),
                &open,
                "what the graph is; each operation takes the file as it is",
            );
            return (self.cannot(format))
                .key("reason", format.to_string())
                .ways(vec![way]);
        }
        let ways = match format {
            Format::Graph => vec!["unpack it: a graph file is opened as it is".to_owned()],
            Format::Map => vec!["read the table that the map was made from".to_owned()],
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
            .ways(way.into_iter().chain([skip]).collect())
    }

    /// The option that leaves out the rows that are not valid.
    fn skip(&self, note: &str) -> Way {
        let call = file::Call {
            skip_invalid: true,
            ..file::Call::default()
        };
        tables::way(self.asked, &call, note)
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
        self.cannot(e)
            .key("reason", e.to_string())
            .why(vec!["The table is read once for each type.".to_owned()])
            .ways(self.as_one_set().into_iter().collect())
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
        }
    }
}

/// Why a column of integers has decimals.
const MISSING: &str = "pandas writes a column of integers as decimals when one of them is missing.";

/// The way of a table whose ends are not known.
pub(super) fn name_ends(note: &str) -> Way {
    Way::new(
        "name the two columns of an edge with --source and --target",
        "name the two columns of an edge with source= and target=",
        note,
    )
}

/// The same where a name may be of another column.
pub(super) fn place_ends(note: &str) -> Way {
    Way::new(
        "give the places of the two columns of an edge with --source and --target",
        "give the places of the two columns of an edge with source= and target=",
        note,
    )
}

/// What is true of the columns at the places `at`, from 0: `column 2 has nodes`, `columns 2 and 3
/// have nodes`, or `score has nodes` where every one is `called` so. `None` for no column.
pub(super) fn have(
    at: &[usize],
    called: impl Fn(usize) -> Option<String>,
    what: &str,
) -> Option<String> {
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

/// The first names that a table has, where `unknown` is none: those that there `are`.
fn names_of(unknown: &UnknownColumn, are: &str) -> String {
    let UnknownColumn { first, columns, .. } = unknown;
    let shown: Vec<String> = first.iter().map(|n| cut(&printable(n), 40)).collect();
    let more = match columns - first.len() {
        0 => String::new(),
        more => format!(", and {more} more"),
    };
    format!("{are}: {}{more}.", shown.join(", "))
}

/// Makes `asked` ask for the column at the `position`, from 1, by the parameter `option` of a read.
fn ask_for(asked: &mut Asked, option: &str, position: usize) {
    if option == "node_id" {
        asked.node_id = Some(position.to_string());
    } else if let Some(call) = file::Call::default().asking(&asked.text, option, position) {
        asked.text = call.on(&asked.text);
    }
}

/// The way of a column that not every file of a table has under one name.
fn one_name() -> Way {
    Way::phrase("give that column one name in all the files", "")
}

/// The way of a column of integers that a program wrote as decimals.
pub(super) fn as_integers(column: &str) -> Way {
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

/// What an identifier of a file with `\\`, `\t`, `\n`, `\r` or `\xff` in it is, where the file is
/// read by the other rule.
#[derive(Clone, Debug)]
pub struct OtherName {
    /// The name.
    pub name: Vec<u8>,
    /// Whether that is as it is written, since the file is read as a piped table, whose escapes are
    /// turned back.
    pub is_as_written: bool,
}

/// What the escapes of a piped table are.
const ESCAPES: &str = "A table that a pipe gets has \\\\ for a backslash, \\t, \\n and \\r for a tab and \
                       the ends of a line, and \\xff for a byte that is not UTF-8.";

impl OtherName {
    /// The name on the line of `node`, as the file has it; and as a pipe writes them, which tells them
    /// apart, the two that it may be: the one that is written, and the one with its escapes turned back.
    fn of_line(&self, node: &[u8]) -> [String; 3] {
        let (written, turned) = match self.is_as_written {
            true => (&*self.name, node),
            false => (node, &*self.name),
        };
        [
            as_text(written).into_owned(),
            escaped(written),
            escaped(turned),
        ]
        .map(|name| printable(&name))
    }
}

/// The ways that name each node by one rule; of a list that is read as it is `written`, whose names
/// may be the first column of a piped table, also the one that keeps the rule of that.
fn by_one_rule(written: bool) -> Vec<Way> {
    let piped = "keep two columns of a piped table (cut -f 1,2): its escapes are turned back";
    let csv = "give a CSV table, as --out FILE.csv writes it: a name is there as it is";
    let ways = [written.then_some(piped), Some(csv)];
    (ways.into_iter().flatten().map(|way| Way::phrase(way, ""))).collect()
}

/// An identifier on `line` of the file `file` that may be two nodes of `graph`, `node` and
/// `other`: nothing says whether its backslashes are escapes.
#[must_use]
pub fn two_names_in_file(
    node: &[u8],
    other: &OtherName,
    (file, line): (&str, u64),
    graph: &str,
) -> Message {
    let [there, written, turned] = other.of_line(node);
    let headline = format!(
        "{there}, on line {} of {file}, may be two nodes of {graph}: {written} and {turned}.",
        count(line)
    );
    Message::new("InvalidInput", headline)
        .key("node", &*as_text(node))
        .why(vec![ESCAPES.to_owned()])
        .ways(by_one_rule(!other.is_as_written))
}

/// Identifiers of the file `file` that are not nodes of `graph`: `unknown` of the `given`
/// there, the first of them `node`, on `line`, with what it is by the other rule.
#[must_use]
pub fn unknown_in_file(
    (node, other): (&[u8], Option<&OtherName>),
    (file, line): (&str, u64),
    graph: &str,
    (unknown, given): (u64, u64),
) -> Message {
    let both = other.map(|other| other.of_line(node));
    let first = both
        .as_ref()
        .map_or_else(|| printable(&shown(node)), |[there, ..]| there.clone());
    let line = count(line);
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
    let message = message.key("node", &*as_text(node));
    match other.zip(both) {
        Some((other, [_, written, turned])) => {
            let read = format!(
                "As it is written it is {written}, and with its escapes turned back {turned}."
            );
            let why = [message.why.clone(), vec![read, ESCAPES.to_owned()]].concat();
            let ways = [vec![check], by_one_rule(!other.is_as_written)].concat();
            message.why(why).ways(ways)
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

/// A table of `operation` that leaves as data, of a `graph` built of these `inputs`, where `count`
/// nodes have a name that is not UTF-8, the `first` of them among them. `piped` is the operation of a call
/// in Python and the path of the graph: the output of its command has all the rows.
#[must_use]
pub fn names_not_utf8(
    (operation, graph): (&str, &str),
    inputs: &[Input],
    (first, count): (&[u8], u64),
    piped: Option<(&Entry, &str)>,
) -> Message {
    let first = cut(&printable(&shown(first)), 40);
    let nodes = counted(count, "node has", "nodes have");
    let reason = format!(
        "{nodes} a name that is not UTF-8, the first {first}. A table holds text in UTF-8, \
         and two such names could become one"
    );
    let file = match inputs {
        [one] => &*one.name,
        _ => "FILE",
    };
    let is_a = |ending: &str| {
        let extension = Path::new(file).extension();
        extension.is_some_and(|written| written.eq_ignore_ascii_case(ending))
    };
    let compression = if is_a("gz") {
        Compression::Gzip
    } else if is_a("zst") {
        Compression::Zstd
    } else {
        Compression::None
    };
    let convert = if is_a("parquet") {
        Way::phrase(
            &format!("write the names in {file} as text, then read it again"),
            "",
        )
    } else if cfg!(windows) {
        Way::phrase(&format!("convert {file} to UTF-8, then read it again"), "")
    } else {
        Way::phrase(
            &converted(file, compression, "iconv -f CP1252 -t UTF-8", ""),
            "if they are in CP1252, as most are; then read NEW",
        )
    };
    let piped = piped.map(|(entry, path)| {
        let is_node = |p: &&Param| matches!(p.ty, Type::Node | Type::Nodes) && p.default.is_none();
        let (verb, node) = match entry.is_query() {
            true => ("query", "NODE..."),
            false => ("run", "NODE"),
        };
        let (nodes, given) = match entry.params.iter().find(is_node) {
            Some(_) => (&[node][..], "the nodes and the options"),
            None => (&[][..], "the options"),
        };
        let name = entry.name.replace('_', "-");
        let command = command(&format!("{verb} {name}"), path, nodes);
        let note = format!(
            "in a shell, with {given} of the call: every row, between tabs, with {first} for that name"
        );
        Way::phrase(&format!("{command} > FILE"), &note)
    });
    Message::new(
        "Unsupported",
        format!("A table cannot hold the names of {graph}."),
    )
    .why(vec![format!("{reason}.")])
    .key("operation", operation)
    .key("reason", reason)
    .ways(piped.into_iter().chain([convert]).collect())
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
    Message::new(
        "Unsupported",
        format!("A CSV file cannot hold the names of {graph}."),
    )
    .why(vec![format!("{reason}.")])
    .key("operation", "export")
    .key("reason", reason)
    .ways(vec![way])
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
