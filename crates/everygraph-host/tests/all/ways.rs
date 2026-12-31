// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The options that a refusal prints, and that of a first line that is a guess: each is run as it is
//! printed, ends with a graph, and its edges are the rows of the table that the generator wrote, but
//! those that its words name.
//!
//! The tables have what an option may stumble on: a title of words, of a number or of two lines over
//! rows without a header, cells without a value and `NA`, ends that have a value in no row or in the
//! first alone, a rule under the names or among the rows, one name of two columns, the print of a data
//! frame, and options that are given already. The source of truth is the list of the rows.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use everygraph_core::{Budget, Memory};
use everygraph_host::build::{Asked, PrepareError, Reader, prepare};
use everygraph_host::message::invalid_input;
use everygraph_host::render::Surface;
use everygraph_ingest::build::BuildError;
use everygraph_ingest::ids::Keys;
use everygraph_ingest::table::{EdgeTable, Say};
use everygraph_ingest::text::{Delimiter, FirstLine, Header, IdType, OnInvalid};
use everygraph_io::table::{Format, TableWriter, Type, Values};
use everygraph_oracle::rng::SplitMix64;

use crate::headers::with;

const BUDGET: u64 = 1 << 30;

/// The words that stand for no value unless the nodes are asked for as text.
const NONE: [&str; 4] = ["NA", "-", "?", "nan"];

fn below(rng: &mut SplitMix64, bound: usize) -> usize {
    usize::try_from(rng.below(bound as u64)).unwrap()
}

fn one_of<T: Copy>(rng: &mut SplitMix64, of: &[T]) -> T {
    of[below(rng, of.len())]
}

/// A table, as its generator wrote it.
#[derive(Debug)]
struct Table {
    /// The names of its columns, where it has a header.
    names: Option<Vec<String>>,
    /// Their line, from 1.
    names_line: usize,
    rows: Vec<Vec<String>>,
    /// The mark between its cells; `None` for blanks.
    mark: Option<char>,
    /// The line of its first row, from 1.
    first_line: usize,
    text: String,
    /// Whether it is one in Parquet, whose words are text and whose rows no option knows.
    is_parquet: bool,
}

/// The cells of a column of `rows` nodes. In three of six kinds some have no value, or none has.
fn nodes(rng: &mut SplitMix64, rows: usize) -> Vec<String> {
    let kind = below(rng, 6);
    let none = one_of(rng, &["", "", "NA", "-", "?"]);
    let has_none = kind > 2;
    let are_none = kind == 5 && rng.chance(400);
    let is_first_alone = has_none && rng.chance(100);
    let mut cell = |at: usize| match kind % 3 {
        _ if are_none || is_first_alone && at > 0 => none.to_owned(),
        _ if has_none && !is_first_alone && (at == 0 || rng.chance(250)) => none.to_owned(),
        0 => one_of(
            rng,
            &["anna", "bruno", "carla", "de luca", "TP53", "Rossi, Ada"],
        )
        .to_owned(),
        1 => rng.below(40).to_string(),
        _ => format!("u{}", rng.below(90)),
    };
    let mut cells: Vec<_> = (0..rows).map(&mut cell).collect();
    if !is_first_alone {
        let at = below(rng, rows);
        cells.swap(0, at);
    }
    cells
}

/// The cells of a column that is of no node: a note, a number, or an amount.
fn others(rng: &mut SplitMix64, rows: usize) -> Vec<String> {
    let kind = below(rng, 5);
    let hole = below(rng, rows);
    let cell = |at: usize| match kind {
        0 | 1 if at == hole => String::new(),
        0 => ["x", "y", "ok", "late"][at % 4].to_owned(),
        1 | 2 => (at + 1).to_string(),
        3 => format!("{}.{}", 1 + at, 10 + at),
        _ => format!("{},{:03}.50", 1 + at, 7 * at),
    };
    (0..rows).map(cell).collect()
}

/// A table of two ends and up to two other columns, with its lines.
fn table(rng: &mut SplitMix64) -> Table {
    let is_frame = rng.chance(120);
    let rows = 3 + below(rng, 8);
    let mark = match is_frame {
        true => None,
        false => one_of(
            rng,
            &[Some(','), Some(','), Some('\t'), Some(';'), Some('|'), None],
        ),
    };
    let mut columns = vec![nodes(rng, rows), nodes(rng, rows)];
    for at in 0..rows {
        // The same as another: a word above numbers names them. A line of tabs alone is an empty one at the top.
        if columns.iter().all(|cells| cells[at].is_empty()) {
            let some = columns[0].iter().find(|cell| !cell.is_empty()).cloned();
            columns[0][at] = some.unwrap_or_else(|| "7".to_owned());
        }
    }
    let others_of = below(rng, 3);
    columns.extend((0..others_of).map(|_| others(rng, rows)));
    let ends = [
        ["user", "manager"],
        ["who", "whom"],
        ["from", "to"],
        ["a", "b"],
        ["node", "friend"],
    ];
    let names = one_of(rng, &ends).into_iter().chain(["note", "amount"]);
    let mut names: Vec<String> = names.take(columns.len()).map(str::to_owned).collect();
    if rng.chance(150) {
        // Two columns have one name.
        names[below(rng, columns.len())] = names[below(rng, columns.len())].clone();
    }
    let title = one_of(
        rng,
        &[
            "",
            "",
            "",
            "Export of the network\n",
            "Export of the network\n\n",
            "Payments 2026\n\n",
            "5\n",
            "2026\n",
            "Our friends of 2026\nmade by Anna\n\n",
            "# exported today\n",
        ],
    );
    // One with a word for each column, or for each and the index, has the form of their names.
    let words = title
        .lines()
        .next()
        .unwrap_or("")
        .split_whitespace()
        .count();
    let is_like_names = words == columns.len() || is_frame && words == columns.len() + 1;
    let title = match mark.is_none() && is_like_names {
        true => "",
        false => title,
    };
    let mut text = title.to_owned();
    let has_header = is_frame || rng.chance(600);
    let mut lines_above = title.lines().count() + usize::from(has_header);
    if is_frame {
        // Its names and its cells have no blank and no hole, and are to the right.
        for cell in columns.iter_mut().flatten() {
            *cell = match &**cell {
                "" => "NaN".to_owned(),
                cell => cell.replace(", ", "").replace(' ', ""),
            };
        }
        columns.insert(0, (0..rows).map(|at| at.to_string()).collect());
        names.insert(0, String::new());
        let widths: Vec<_> = (columns.iter().zip(&names))
            .map(|(cells, name)| cells.iter().chain([name]).map(String::len).max().unwrap())
            .collect();
        let line = |cells: Vec<&String>| {
            let cells = cells.into_iter().zip(&widths);
            let cells: Vec<_> = cells
                .map(|(cell, width)| format!("{cell:>width$}"))
                .collect();
            cells.join("  ") + "\n"
        };
        text += &line(names.iter().collect());
        for at in 0..rows {
            text += &line(columns.iter().map(|cells| &cells[at]).collect());
        }
        // The line of the names starts with the first of them.
        names.remove(0);
    } else {
        let between = mark.unwrap_or(' ').to_string();
        let line = |cells: Vec<&String>| {
            let quoted = |cell: &&String| match cell.contains(&between)
                || cell.is_empty() && mark.is_none()
            {
                true => format!("\"{cell}\""),
                false => (*cell).clone(),
            };
            cells.iter().map(quoted).collect::<Vec<_>>().join(&between) + "\n"
        };
        if has_header {
            text += &line(names.iter().collect());
            if rng.chance(100) {
                lines_above += 1;
                let rule: Vec<_> = names
                    .iter()
                    .map(|name| "-".repeat(name.len() + 1))
                    .collect();
                text += &(rule.join(&between) + "\n");
            }
        }
        let drawn = rng.chance(100).then(|| below(rng, rows));
        for at in 0..rows {
            text += &line(columns.iter().map(|cells| &cells[at]).collect());
            if drawn == Some(at) {
                text += &(vec!["----"; columns.len()].join(&between) + "\n");
            }
        }
    }
    Table {
        names: has_header.then_some(names),
        names_line: title.lines().count() + 1,
        rows: (0..rows)
            .map(|at| columns.iter().map(|cells| cells[at].clone()).collect())
            .collect(),
        mark,
        first_line: lines_above + 1,
        text,
        is_parquet: false,
    }
}

/// A table in Parquet at `path`, whose names may be of no node, or none.
fn in_parquet(rng: &mut SplitMix64, path: &Path) -> Table {
    let rows = 1 + below(rng, 6);
    let mut names = vec!["who", "whom", "", "Unnamed: 1", "score", "user", "amount"];
    let columns = 2 + below(rng, 3);
    let names: Vec<&str> = (0..columns)
        .map(|_| names.swap_remove(below(rng, names.len())))
        .collect();
    let is_text = rng.chance(500);
    let mut cells: Vec<Vec<String>> = Vec::new();
    let mut types = Vec::new();
    for _ in 0..columns {
        let (kind, none) = (one_of(rng, &[is_text, is_text, !is_text]), below(rng, 5));
        let mut cell = |_| match none {
            0 => String::new(),
            1 | 2 if rng.chance(300) => String::new(),
            _ if kind => one_of(rng, &["anna", "NA", "7", "-"]).to_owned(),
            _ => below(rng, 40).to_string(),
        };
        cells.push((0..rows).map(&mut cell).collect());
        types.push(if kind {
            Type::Text(true)
        } else {
            Type::I64(true)
        });
    }
    let file = fs::File::create(path).unwrap();
    let schema: Vec<(&str, Type)> = names.iter().copied().zip(types.iter().copied()).collect();
    let mut table =
        TableWriter::create(file, Format::Parquet, &schema, &[], &Memory::unlimited()).unwrap();
    let texts: Vec<Vec<Option<String>>> = (cells.iter())
        .map(|cells| {
            cells
                .iter()
                .map(|cell| Some(cell.clone()).filter(|cell| !cell.is_empty()))
                .collect()
        })
        .collect();
    let numbers: Vec<Vec<Option<i64>>> = (cells.iter())
        .map(|cells| cells.iter().map(|cell| cell.parse().ok()).collect())
        .collect();
    let values: Vec<_> = (types.iter().zip(texts.iter().zip(&numbers)))
        .map(|(kind, (texts, numbers))| match kind {
            Type::Text(_) => Values::Text(texts),
            _ => Values::I64(numbers),
        })
        .collect();
    table.write(&values).unwrap();
    table.finish().unwrap();
    Table {
        names: Some(names.into_iter().map(str::to_owned).collect()),
        names_line: 0,
        rows: (0..rows)
            .map(|at| cells.iter().map(|cells| cells[at].clone()).collect())
            .collect(),
        mark: None,
        first_line: 1,
        text: String::new(),
        is_parquet: true,
    }
}

/// Writes a table in Parquet at `path`, a row of the numbers 1, 2 and so on under these `names`.
fn integers(path: &Path, names: &[&str]) {
    let file = fs::File::create(path).unwrap();
    let schema: Vec<_> = names.iter().map(|&name| (name, Type::I64(false))).collect();
    let mut table =
        TableWriter::create(file, Format::Parquet, &schema, &[], &Memory::unlimited()).unwrap();
    let cells: Vec<[Option<i64>; 1]> = (1..).take(names.len()).map(|n| [Some(n)]).collect();
    let values: Vec<_> = cells.iter().map(|cell| Values::I64(cell)).collect();
    table.write(&values).unwrap();
    table.finish().unwrap();
}

/// The options that a call has already.
fn given(rng: &mut SplitMix64, path: &Path) -> Asked {
    let mut asked = Asked {
        path: path.to_owned(),
        ..Asked::default()
    };
    if rng.chance(300) {
        asked.text.on_invalid = OnInvalid::Skip;
    }
    match rng.below(16) {
        0 => asked.text.header = Header::Present,
        1 => asked.text.header = Header::Absent,
        2 => asked.text.ids = IdType::String,
        3 => asked.text.source = Some("2".to_owned()),
        4 => asked.text.weight = Some("3".to_owned()),
        5 => asked.text.skip_lines = 1,
        6 => asked.text.weight = Some("amount".to_owned()),
        7 => asked.text.source = Some(one_of(rng, &["user", "from", "node"]).to_owned()),
        _ => {}
    }
    asked
}

/// What a read gives: its edges and how it was read, or its refusal.
struct Read {
    edges: Vec<[String; 2]>,
    ends: [usize; 2],
    weight: Option<usize>,
    has_header: bool,
    is_guessed: bool,
    delimiter: Delimiter,
    /// The options of the other reading of the first line.
    if_first: Option<String>,
}

fn edges_of<E: EdgeTable>(table: &E, memory: &Memory) -> Result<Vec<[String; 2]>, BuildError> {
    fn ids(keys: Keys<'_>) -> Vec<String> {
        match keys {
            Keys::Int(ids) => ids.iter().map(i64::to_string).collect(),
            Keys::UInt(ids) => ids.iter().map(u64::to_string).collect(),
            Keys::Bytes { bytes, first, ends } => {
                let starts = std::iter::once(&first).chain(ends);
                let text = starts.zip(ends).map(|(&start, &end)| &bytes[start..end]);
                text.map(|id| str::from_utf8(id).unwrap().to_owned())
                    .collect()
            }
            Keys::Coded { values, codes } => {
                let values = ids(*values);
                let of = |&code: &u32| values[usize::try_from(code).unwrap()].clone();
                codes.iter().map(of).collect()
            }
        }
    }
    let blocks = table.blocks()?;
    let mut buffers = table.buffers(memory);
    let mut tallies = table.tallies(blocks);
    let mut edges = Vec::new();
    for block in 0..blocks {
        let tally = table.read_block(block, &mut buffers, Say::All(None), |batch| {
            let ends = ids(batch.source).into_iter().zip(ids(batch.target));
            edges.extend(ends.map(|(source, target)| [source, target]));
            Ok::<_, BuildError>(())
        })?;
        tallies.record(block, tally);
    }
    table.summarize(tallies.into_tallies())?;
    Ok(edges)
}

fn read(asked: &Asked) -> Result<Read, BuildError> {
    let memory = Memory::from(Arc::new(Budget::new(BUDGET)));
    let prepared = match prepare(asked, &memory) {
        Ok(prepared) => prepared,
        Err(PrepareError::Read(e)) => return Err(e),
        Err(e) => panic!("{e:?}"),
    };
    let layout = prepared.reader.layout();
    Ok(Read {
        edges: match &prepared.reader {
            Reader::Text(text) => edges_of(&**text, &memory)?,
            Reader::Parquet(table) => edges_of(&**table, &memory)?,
        },
        ends: [layout.source, layout.target],
        weight: layout.weight,
        has_header: layout.header.is_some(),
        is_guessed: layout.first_line == FirstLine::Guessed,
        delimiter: layout.delimiter,
        if_first: prepared
            .reading
            .header(Surface::Command, 80)
            .and_then(|(_, other)| {
                let other = other?;
                Some(other.split_once(": ")?.1.to_owned())
            }),
    })
}

/// What the words of an option say of the lines of a text.
#[derive(Debug, Default)]
struct Words {
    /// The line that is an edge, and the one that names the columns.
    lines: [Option<usize>; 2],
    /// The lines above this one are a title.
    title: Option<usize>,
    /// The rows that are left out.
    left_out: usize,
    /// Whether another question comes then.
    asks: bool,
}

impl Words {
    fn of(note: &str) -> Self {
        let after = |what: &str| note.split_once(what).map(|(_, rest)| rest);
        let before = |what: &str| {
            let said = note.split_once(what)?.0;
            said.rsplit(' ').next()?.replace(',', "").parse().ok()
        };
        let number = |rest: Option<&str>| rest?.split(' ').next()?.parse().ok();
        let invalid = |are| {
            note.contains(are)
                .then(|| before(" of the first "))
                .flatten()
        };
        Self {
            lines: [before(" is an edge"), before(" names the columns")],
            title: match note.contains("line 1 is a title") {
                true => Some(2),
                false => number(after("the lines above line ")),
            },
            left_out: invalid("not valid, and left out")
                .or_else(|| before(" row fewer").or_else(|| before(" rows fewer")))
                .unwrap_or(0),
            asks: note.contains("is asked then"),
        }
    }
}

impl Table {
    /// The names, or the row, on this `line` of the file.
    fn on_line(&self, line: usize) -> Option<&Vec<String>> {
        match line.checked_sub(self.first_line) {
            Some(at) => self.rows.get(at),
            None => self.names.as_ref(),
        }
    }

    /// The first line after so many that are passed over, comments, rules and empty ones left out.
    fn top(&self, skipped: u64) -> usize {
        let skipped = usize::try_from(skipped).unwrap();
        let mut lines = (1..).zip(self.text.lines()).skip(skipped);
        let is_passed =
            |line: &str| line.is_empty() || line.starts_with('#') || line.contains("--");
        let top = lines.find(|(_, line)| !is_passed(line));
        top.map_or(0, |(at, _)| at)
    }

    /// What is wrong with the graph `read` of the call `asked`, whose option has the words `said`.
    fn wrong(&self, (given, asked): (&Asked, &Asked), read: &Read, said: &Words) -> Option<String> {
        let mark = match read.delimiter {
            Delimiter::Byte(mark) => Some(char::from(mark)),
            _ => None,
        };
        if read.edges.is_empty() && !std::ptr::eq(given, asked) {
            return Some("a graph without an edge".to_owned());
        }
        if mark != self.mark {
            // It is another table, whose cells the generator does not have.
            return None;
        }
        let ends = |cells: &[String]| {
            read.ends
                .map(|at| cells.get(at).cloned().unwrap_or_default())
        };
        let mut edges = read.edges.clone();
        let mut left_out = 0;
        let is_as_text = asked.text.ids == IdType::String;
        let is_none = |cell: &String| {
            cell.is_empty()
                || !is_as_text && !self.is_parquet && (NONE.contains(&&**cell) || cell == "NaN")
        };
        let is_valid = |row: &[String]| {
            let weight = read.weight.and_then(|at| row.get(at));
            let is_number = |cell: &String| cell.parse::<f64>().is_ok();
            !ends(row).iter().any(is_none) && weight.is_none_or(is_number)
        };
        let is_passed = |line: usize| u64::try_from(line).unwrap() <= asked.text.skip_lines;
        // Those that must be there take their edges first.
        let mut rows: Vec<_> = (self.first_line..).zip(&self.rows).collect();
        rows.reverse();
        rows.sort_by_key(|&(line, row)| is_passed(line) || !is_valid(row));
        for (line, row) in rows {
            let place = edges.iter().position(|edge| *edge == ends(row));
            if let Some(place) = place {
                edges.remove(place);
                continue;
            }
            // The first line that is read, where nothing or the caller says that it has the names.
            let is_top = self.top(asked.text.skip_lines) == line
                && (read.is_guessed && read.has_header || asked.text.header == Header::Present);
            let is_said = u64::try_from(line).unwrap() <= given.text.skip_lines
                || said.title.is_some_and(|title| line < title)
                || said.lines[1] == Some(line)
                || is_top
                || is_passed(line) && !is_valid(row);
            if is_said {
                continue;
            }
            if is_passed(line) || is_valid(row) {
                return Some(format!("line {line} is left out, and nothing says it"));
            }
            left_out += 1;
        }
        // The names may be a row that is not valid, under a title that names the columns.
        if let Some(names) = &self.names
            && said.lines[1].is_some_and(|line| line < self.names_line)
            && !edges.contains(&ends(names))
        {
            left_out += 1;
        }
        // Rows that were not to be refused are left out by the caller's own word, and the lines of a
        // title that is read are rows too.
        let passed = usize::try_from(asked.text.skip_lines).unwrap();
        let most = left_out + (self.first_line - 1).saturating_sub(passed);
        if said.left_out > 0 && !(left_out..=most).contains(&said.left_out) {
            return Some(format!(
                "{left_out} rows are left out, and not {}",
                said.left_out
            ));
        }
        let is_said = |edge: &[String; 2]| {
            let names = self.names.as_ref().map(|names| ends(names));
            let is_line = said.lines[0]
                .is_some_and(|line| self.on_line(line).is_none_or(|cells| ends(cells) == *edge));
            // The second line of a title may have as many words as the table has columns. The table that
            // starts there, as the option says, has it and the names below it.
            let top = self.top(asked.text.skip_lines);
            let title = self
                .text
                .lines()
                .nth(1)
                .filter(|_| (2..self.names_line).contains(&top));
            let of_title = title.is_some_and(|line| {
                let words: Vec<_> = line.split_whitespace().map(str::to_owned).collect();
                ends(&words) == *edge || names.as_ref() == Some(edge)
            });
            is_line
                || of_title
                || (read.is_guessed || asked.text.header == Header::Absent)
                    && names.as_ref().is_none_or(|names| names == edge)
        };
        edges
            .iter()
            .find(|edge| !is_said(edge))
            .map(|edge| format!("{edge:?} is no row of the table"))
    }

    /// Runs the call `asked`, whose option has the words `said`, and each option of its refusal.
    fn follow(
        &self,
        (given, asked): (&Asked, &Asked),
        said: &Words,
        way: &str,
        options: &mut usize,
    ) -> Result<(), String> {
        match read(asked) {
            Ok(graph) => {
                if let Some(wrong) = self.wrong((given, asked), &graph, said) {
                    return Err(format!("{way}\n    {wrong}: {:?}", graph.edges));
                }
                if let Some(other) = &graph.if_first {
                    *options += 1;
                    let other = read(&with(asked, other).unwrap());
                    let other =
                        other.map_err(|e| format!("{way}\n    the other first line: {e}"))?;
                    if other.ends != graph.ends || other.has_header == graph.has_header {
                        return Err(format!(
                            "{way}\n    the other first line: {:?}",
                            other.edges
                        ));
                    }
                }
                Ok(())
            }
            Err(_) if !way.is_empty() && !said.asks => Err(format!("{way}\n    is refused")),
            Err(e) => {
                let message = invalid_input(&e, asked, BUDGET)
                    .ok_or_else(|| format!("{way}{e}: no message"))?;
                // The names of a column that an option asks for are then those of this line.
                let top = message.why.iter().find_map(|line| {
                    let line = line.strip_prefix("Line ")?;
                    let (line, _) = line.split_once(" was taken for the names")?;
                    line.parse().ok()
                });
                for one in &message.ways {
                    let is_run = one.command.starts_with("--")
                        && !["MARK", "NAME", "FILE"]
                            .iter()
                            .any(|of| one.command.contains(of));
                    if is_run {
                        *options += 1;
                        let next = with(asked, &one.command).unwrap();
                        let way = format!("{way}{} ({}) ", one.command, one.note);
                        let mut said = Words::of(&one.note);
                        said.lines[1] = said.lines[1].or(top);
                        self.follow((given, &next), &said, &way, options)?;
                    }
                }
                Ok(())
            }
        }
    }
}

fn file(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ways");
    fs::create_dir_all(&dir).unwrap();
    dir.join(name)
}

/// Each option of a text ends, and gives the rows that the generator wrote.
#[test]
fn each_option_that_is_printed_gives_the_rows_of_the_table() {
    let mut rng = SplitMix64::new(0x1216_0001);
    let path = file("table.csv");
    let (mut wrong, mut count, mut options) = (String::new(), 0, 0);
    for case in 0..8_000 {
        let table = table(&mut rng);
        let asked = given(&mut rng, &path);
        fs::write(&path, &table.text).unwrap();
        if let Err(found) = table.follow((&asked, &asked), &Words::default(), "", &mut options) {
            count += 1;
            if count <= 12 {
                writeln!(
                    wrong,
                    "{case}: {:?}\n{:?}\n{found}\n",
                    asked.text, table.text
                )
                .unwrap();
            }
        }
    }
    assert!(count == 0, "{count} tables of {options} options\n{wrong}");
    assert!(options > 8_000, "{options}");
}

/// The same of a file in Parquet, whose options come from its names and its types.
#[test]
fn each_option_of_a_table_in_parquet_gives_its_rows() {
    let mut rng = SplitMix64::new(0x1216_0002);
    let path = file("table.parquet");
    let (mut wrong, mut count, mut options) = (String::new(), 0, 0);
    for case in 0..500 {
        let table = in_parquet(&mut rng, &path);
        let mut asked = Asked {
            path: path.clone(),
            ..Asked::default()
        };
        if rng.chance(300) {
            asked.text.on_invalid = OnInvalid::Skip;
        }
        if let Err(found) = table.follow((&asked, &asked), &Words::default(), "", &mut options) {
            count += 1;
            if count <= 12 {
                writeln!(
                    wrong,
                    "{case}: {:?} {:?} {:?}\n{found}\n",
                    asked.text.on_invalid, table.names, table.rows
                )
                .unwrap();
            }
        }
    }
    assert!(count == 0, "{count} tables of {options} options\n{wrong}");
    assert!(options > 250, "{options}");
}

/// The options of the refusals of small tables, and none where no row is valid.
#[test]
fn a_refusal_prints_the_options_that_give_a_graph() {
    let path = file("small.csv");
    let printed = |text: &str, call: &str| {
        fs::write(&path, text).unwrap();
        let asked = Asked {
            path: path.clone(),
            ..Asked::default()
        };
        let asked = with(&asked, call).unwrap_or(asked);
        let error = read(&asked).err()?;
        let ways = invalid_input(&error, &asked, BUDGET).unwrap().ways;
        let options = ways.into_iter().map(|way| way.command);
        Some(
            options
                .filter(|way| way.starts_with("--"))
                .collect::<Vec<_>>(),
        )
    };
    // A title over rows without a header, one of which has no last cell.
    for hole in 0..5 {
        let rows = ["1,2", "2,3", "3,4", "4,5", "5,6"];
        let row = |(at, row)| format!("{row},{}\n", if at == hole { "" } else { "y" });
        let rows: String = rows.into_iter().enumerate().map(row).collect();
        for (title, skip) in [
            ("Export of the network\n\n", 2),
            ("Export of the network\n", 1),
        ] {
            let text = format!("{title}{rows}");
            let ways = printed(&text, "");
            let plain = format!("--skip-lines {skip}");
            let with = |header: &str| format!("{plain} --header {header}");
            let is_right =
                ways == Some(vec![plain.clone()]) || ways == Some(vec![with("yes"), with("no")]);
            assert!(is_right, "{text}{ways:?}");
        }
    }
    let many = format!("user,manager\n{}", "anna,NA\n".repeat(200));
    // A row of another form after the first 100: the option of the others leaves it out.
    let late = |other: &str| {
        let row = |at| match at {
            115 => format!("{other}\n"),
            200 => "8,9,x\n".to_owned(),
            _ => format!("{at},{at}\n"),
        };
        format!("from,to\n{}", (0..300).map(row).collect::<String>())
    };
    let (word, negative) = (late("7,NA"), late("-5,3"));
    let two_lines = "Our friends of 2026\nmade by Anna\n\nwho whom city\nanna p1 Rome\nn/a p2 Oslo\n\
                     carla p3 n/a\ndan n/a Rome\n";
    let either = ["--header yes --ids string", "--header no --ids string"];
    let twice = "from,to,to,w,w\nanna,bruno,carla,1,2\nbruno,carla,dario,3,4\n";
    let (report, payments) = (
        format!("Report\n{twice}"),
        format!("Payments, 2026\n{twice}"),
    );
    let cases: [(&str, &str, &[&str]); 22] = [
        // A name that no shell of Windows reads is asked for by its position.
        (
            "day\tx,who,whom\n2026-01-02,anna,bruno\n2026-01-03,bruno,carla\n",
            "",
            &["--source who --target whom", "--source 1 --target who"],
        ),
        // Of a name that two columns have, each has an option, also below a title.
        (
            &report,
            "",
            &["--skip-lines 1 --target 2", "--skip-lines 1 --target 3"],
        ),
        (
            &report,
            "--target 3 --weight w",
            &["--skip-lines 1 --weight 4", "--skip-lines 1 --weight 5"],
        ),
        (
            &report,
            "--weight w",
            &[
                "--skip-lines 1 --target 2 --weight 4",
                "--skip-lines 1 --target 3 --weight 4",
                "--skip-lines 1 --target 2 --weight 5",
                "--skip-lines 1 --target 3 --weight 5",
            ],
        ),
        (
            &payments,
            "",
            &["--skip-lines 1 --target 2", "--skip-lines 1 --target 3"],
        ),
        // Whatever the line above it looks like, a table starts where the rows have one form.
        ("5\n1,2\n2,3\n3,4\n", "", &["--skip-lines 1"]),
        ("2026\n1 2\n2 3\n3 4\n", "", &["--skip-lines 1"]),
        (
            two_lines,
            "",
            &[
                "--skip-lines 1 --header yes --skip-invalid",
                "--skip-lines 1 --header no --skip-invalid",
                "--skip-lines 3 --header yes --skip-invalid",
                "--skip-lines 3 --header no --skip-invalid",
            ],
        ),
        // Text makes the first line a row, or not.
        ("u1,u2\nu3,NA\nu4,NA\nu5,NA\n", "", &either),
        (
            "Two lines\nof a title\n\ngina@x.it;carla@x.it\nNaN;ada@x.it\nNaN;bruno@x.it\n",
            "",
            &[
                "--skip-lines 3 --header yes --ids string",
                "--skip-lines 3 --header no --ids string",
            ],
        ),
        (
            &word,
            "",
            &["--ids string --skip-invalid", "--skip-invalid"],
        ),
        (
            &negative,
            "",
            &["--ids int64 --skip-invalid", "--skip-invalid"],
        ),
        (&word, "--ids string", &["--skip-invalid"]),
        (
            "user,manager\nanna,NA\nbruno,NA\ncarla,NA\n",
            "",
            &["--ids string"],
        ),
        (
            "user,manager\nanna,-\nbruno,-\ncarla,-\n",
            "",
            &["--ids string"],
        ),
        (&many, "", &["--ids string"]),
        ("1,NA\n2,NA\n3,NA\n", "", &["--ids string"]),
        ("a,b\n+,-\n-,+\n", "", &["--ids string"]),
        (
            "user,manager\nanna,NA\nbruno,NA\n",
            "--skip-invalid",
            &["--ids string"],
        ),
        // No option gives an end to a row that has none.
        ("user,manager\nanna,\nbruno,\n", "", &[]),
        ("from,to\nanna,\nbruno,\n", "", &[]),
        ("from,to\nanna,\nbruno,\n", "--skip-invalid", &[]),
    ];
    for (text, call, options) in cases {
        let options = options.iter().map(|&option| option.to_owned()).collect();
        assert_eq!(printed(text, call), Some(options), "{text} {call}");
    }
}

/// A name that two columns have is refused with their positions, and each option that is printed is
/// the call, on both surfaces, that reads the one at that position. A column that gives no graph has
/// no option, and where no position tells them apart, the way is to name them.
#[test]
fn a_name_of_two_columns_is_refused_with_the_call_for_each() {
    let (path, nodes) = (file("two.csv"), file("two-nodes.parquet"));
    let refused = |path: &Path, call: &str| {
        let asked = Asked {
            path: path.to_owned(),
            ..Asked::default()
        };
        let asked = match call {
            "" => asked,
            _ => with(&asked, call).unwrap(),
        };
        let error = read(&asked).err().expect(call);
        let message = invalid_input(&error, &asked, BUDGET).unwrap();
        let ways = message.ways.into_iter();
        let ways: Vec<_> = ways
            .map(|way| [way.command, way.python, way.note])
            .collect();
        (message.why.join(" "), ways)
    };
    let row = "anna,bruno,1767225600,1767225601,person\n";
    fs::write(&path, format!("who,whom,when,when,kind\n{row}")).unwrap();
    for (option, rest, python) in [
        ("source", "", "source=4"),
        ("target", "", "target=4"),
        ("weight", "", "weight=4"),
        ("time", "", "time=4"),
        (
            "source-type",
            " --target-type kind",
            "source_type=4, target_type=\"kind\"",
        ),
        (
            "target-type",
            " --source-type kind",
            "source_type=\"kind\", target_type=4",
        ),
    ] {
        let (why, ways) = refused(&path, &format!("--{option} when{rest}"));
        assert_eq!(why, "Columns 3 and 4 have that name.");
        let [first, second] = &ways[..] else {
            panic!("{option}: {ways:?}");
        };
        assert_eq!(
            [&first[0], &first[2]],
            [&format!("--{option} 3"), "the first of them"]
        );
        let python = format!("eg.read({path:?}, {python})");
        assert_eq!(
            *second,
            [format!("--{option} 4"), python, "the second".to_owned()]
        );
    }
    // One of them has no number; a number that is a name asks for the column of that name, and not for
    // the one at that position; and where one option is not enough, the way says that more are asked for.
    let naming = "give each of them a name of its own";
    let asking = format!("{naming}, or ask for every column by its position");
    for (text, call, option) in [
        ("a,b,when,when\n1,2,3,late\n", "--weight when", "--weight 3"),
        ("a,b,when,when\n1,2,,late\n", "--weight when", &*asking),
        (
            "a,b,3,when,when,4\n1,2,3,4,5,6\n",
            "--weight when",
            "--weight 5",
        ),
        ("a,b,when,when,3,4\n1,2,3,4,5,6\n", "--weight when", naming),
        (
            "2,dst,dst\nanna,bruno,carla\n",
            "--source dst",
            "--source 3",
        ),
        ("from,to,to,w,w\n1,2,3,4,5\n", "--weight w", &*asking),
        (
            "qty,user,item,item\n1,2,3,4\n",
            "--node-types user,item",
            &*asking,
        ),
    ] {
        fs::write(&path, text).unwrap();
        let (_, ways) = refused(&path, call);
        let commands: Vec<_> = ways.iter().map(|[command, ..]| command).collect();
        assert_eq!(commands, [option], "{text}");
    }

    // Below a title the words of each way say which columns it asks for, each of them once.
    let twice = "Report\nfrom,to,to,w,w\nanna,bruno,carla,1,2\nbruno,carla,dario,3,4\n";
    let both = "Report\na,a\n1,2\n2,3\n";
    for (text, call, options) in [
        (
            twice,
            "",
            &[
                ("--target 2", "column 2 is the first named to"),
                ("--target 3", "column 3 is the second named to"),
            ][..],
        ),
        (
            twice,
            "--target 3 --weight w",
            &[
                ("--weight 4", "column 4 is the first named w"),
                ("--weight 5", "column 5 is the second named w"),
            ],
        ),
        (
            both,
            "--source 1 --target a --weight a",
            &[
                (
                    "--target 2 --weight 1",
                    "column 1 is the first named a; column 2 is the second named a",
                ),
                ("--target 2 --weight 2", "column 2 is the second named a"),
            ],
        ),
    ] {
        fs::write(&path, text).unwrap();
        let (_, ways) = refused(&path, call);
        let ways: Vec<_> = (ways.into_iter())
            .map(|[command, _, note]| (command, note))
            .collect();
        let expected = options.iter().map(|(option, column)| {
            let note = format!("its table starts on line 2; {column}");
            (format!("--skip-lines 1 {option}"), note)
        });
        assert_eq!(ways, expected.collect::<Vec<_>>(), "{text}{call}");
    }

    // The folders on the path of a file in Parquet come after its columns.
    let folder = |name: &str, folders: &str, columns: &[&str]| {
        let folder = file(name);
        let own = folder.join(folders);
        fs::create_dir_all(&own).unwrap();
        integers(&own.join("part.parquet"), columns);
        folder
    };
    for (name, folders, columns, why, notes) in [
        (
            "column-and-folder",
            "w=2",
            &["a", "b", "w"][..],
            "Column 3 and the folder w=2 have that name.",
            &["the column of the file", "the folder w=2"][..],
        ),
        (
            "two-folders",
            "w=1/w=2",
            &["a", "b"],
            "The folder w=1 and the folder w=2 have that name.",
            &["the folder w=1", "the folder w=2"],
        ),
        (
            "two-columns-and-folder",
            "w=2",
            &["a", "b", "w", "w"],
            "Columns 3, 4 and the folder w=2 have that name.",
            &["the first of them", "the second", "the folder w=2"],
        ),
        (
            "five-columns",
            "",
            &["a", "b", "w", "w", "w", "w", "w"],
            "Columns 3, 4, 5 and 2 more have that name.",
            &["the first of them", "the second", "the third"],
        ),
    ] {
        let (said, ways) = refused(&folder(name, folders, columns), "--weight w");
        assert_eq!(said, why);
        for (at, ([command, _, note], expected)) in ways.iter().zip(notes).enumerate() {
            assert_eq!(
                [command, note],
                [&format!("--weight {}", at + 3), *expected]
            );
        }
        assert_eq!(ways.len(), notes.len(), "{ways:?}");
    }
    // One of them has another name in the next file: each other one that reads the folder has an option.
    let naming = "give that column one name in all the files";
    for (name, call, [first, second], options) in [
        (
            "other-name",
            "",
            [("", &["a", "b", "b"][..]), ("", &["a", "x", "b"][..])],
            &[("--target 3", "named b")][..],
        ),
        (
            "other-name-asked",
            "--target 2",
            [("", &["a", "b", "b", "b"]), ("", &["a", "x", "b", "b"])],
            &[("--target 3", "named b"), ("--target 4", "named b")],
        ),
        (
            "other-no-name",
            "--weight 4",
            [("", &["a", "b", "", ""]), ("", &["a", "b", "", "x"])],
            &[("--weight 3", "without a name")],
        ),
        (
            "other-folder",
            "--weight 3",
            [("w=1", &["a", "b", "w"]), ("w=2", &["a", "b", "x"])],
            &[("--weight 4", "named w")],
        ),
        // None of that name is in both, or its number is the name of another column.
        (
            "other-names",
            "",
            [("", &["a", "b", "b"]), ("", &["a", "x", "y"])],
            &[],
        ),
        (
            "other-place",
            "",
            [("", &["a", "b", "b", "y"]), ("", &["a", "y", "x", "b"])],
            &[],
        ),
        (
            "other-number",
            "",
            [("", &["a", "b", "b", "3"]), ("", &["a", "x", "b", "3"])],
            &[],
        ),
    ] {
        let path = folder(name, first.0, first.1);
        let own = path.join(second.0);
        fs::create_dir_all(&own).unwrap();
        integers(&own.join("part2.parquet"), second.1);
        let (_, ways) = refused(&path, call);
        let expected = options.iter().map(|(option, column)| {
            let note = format!("another column {column}, in all the files");
            [(*option).to_owned(), note]
        });
        let expected: Vec<_> = (expected.chain([[naming.to_owned(), String::new()]])).collect();
        let printed: Vec<_> = (ways.into_iter())
            .map(|[command, _, note]| [command, note])
            .collect();
        assert_eq!(printed, expected, "{name}");
    }
    // The identifiers of a table of nodes.
    integers(&nodes, &["id", "id"]);
    let edges = folder("edges", "", &["a", "b"]);
    let call = format!("--nodes '{}' --node-id id", nodes.display());
    let (_, ways) = refused(&edges, &call);
    let python = format!("eg.read({edges:?}, nodes={nodes:?}, node_id=2)");
    assert_eq!(ways[1][..2], ["--node-id 2".to_owned(), python]);
}

/// A file in Parquet whose first rows have no edge: the option is printed, and its words say it.
#[test]
fn an_option_says_that_the_first_rows_have_no_edge() {
    let path = file("late.parquet");
    let schema = [
        ("user", Type::I64(true)),
        ("score", Type::I64(true)),
        ("item", Type::I64(true)),
    ];
    let out = fs::File::create(&path).unwrap();
    let mut table =
        TableWriter::create(out, Format::Parquet, &schema, &[], &Memory::unlimited()).unwrap();
    for part in 0..5 {
        let ids: Vec<_> = (0..10_000).map(|at| Some(10_000 * part + at)).collect();
        let items: Vec<_> = ids.iter().map(|id| id.filter(|_| part == 4)).collect();
        let none = vec![None; ids.len()];
        let columns = [Values::I64(&ids), Values::I64(&none), Values::I64(&items)];
        table.write(&columns).unwrap();
    }
    table.finish().unwrap();
    let asked = Asked {
        path,
        ..Asked::default()
    };
    let error = read(&asked).err().unwrap();
    let ways = invalid_input(&error, &asked, BUDGET).unwrap().ways;
    let way = (ways.iter())
        .find(|way| way.command == "--source user --target item --skip-invalid")
        .unwrap_or_else(|| panic!("{ways:?}"));
    let said = "rows have no edge, and are left out";
    assert!(way.note.contains(said), "{}", way.note);
    let edges = read(&with(&asked, &way.command).unwrap()).unwrap().edges;
    assert_eq!(edges.len(), 10_000);
}
