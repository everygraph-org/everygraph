// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Tables of known edges as R, pandas, spreadsheets and other programs write them, whose first line
//! has all the names, one fewer, or a blank one. The source of truth is the list of the edges that
//! each table is written from: a read gives that graph, with its direction, or a refusal, and so
//! does each option that the refusal writes, but for one whose condition is not true of the table, `if
//! the first line is a title`; then another is. No other graph is ever made.

use std::fmt::Write;
use std::fs;
use std::path::Path;
use std::sync::Arc;

use everygraph_core::{Budget, Memory};
use everygraph_host::build::{Asked, PrepareError, Reader, prepare};
use everygraph_host::message::invalid_input;
use everygraph_ingest::build::BuildError;
use everygraph_ingest::text::{Batch, Delimiter, FirstLine, Header, IdType, Ids, OnInvalid};
use everygraph_oracle::rng::SplitMix64;

/// What an option for a column without a name says of the table.
const ROWS: &str = "if the first field of each row is its name";
const LAST: &str = "if the last column has no name";
const TITLE: &str = "if the first line is a title";
const LAST_OR_TITLE: &str = "if it is a title, or the last column has no name";
const END: &str = "if column 1 has nodes";
const SECOND_END: &str = "if column 2 has nodes";

const BUDGET: u64 = 1 << 30;

/// More rows than the layout is settled from.
const ABOVE_SAMPLE: usize = 103;

struct Rng(SplitMix64);

impl Rng {
    fn below(&mut self, bound: usize) -> usize {
        usize::try_from(self.0.below(bound as u64)).unwrap()
    }

    fn one_of<T: Copy>(&mut self, of: &[T]) -> T {
        of[self.below(of.len())]
    }

    /// Once in `n`.
    fn once_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }
}

/// Its source, its target, and its weight or its time where one is asked for.
type Edge = [String; 3];

/// A cell of a table.
#[derive(Clone, Debug, PartialEq)]
enum Cell {
    Text(String),
    Integer(usize),
    Number(String),
    /// No value.
    Empty,
}

impl Cell {
    fn text(&self) -> String {
        match self {
            Self::Text(text) | Self::Number(text) => text.clone(),
            Self::Integer(n) => n.to_string(),
            Self::Empty => String::new(),
        }
    }
}

/// What names the rows.
#[derive(Clone, Copy, Debug, PartialEq)]
enum RowNames {
    /// 1, 2, 3, or from 0.
    Numbers,
    /// Those of the rows that were chosen of a longer table, `3 7 9`.
    Chosen,
    Texts,
}

/// A table of edges: the first two columns are the source and the target.
struct Table {
    names: Vec<&'static str>,
    directed: bool,
    rows: Vec<Vec<Cell>>,
    /// Whether the third column is asked for, by its name, as what it holds.
    is_asked: bool,
    /// Those of the conditions of an option that are true of it.
    is: Vec<&'static str>,
}

impl Table {
    fn new(rng: &mut Rng) -> Self {
        const NAMES: [([&str; 2], bool); 11] = [
            (["who", "whom"], false),
            (["V1", "V2"], false),
            (["a", "b"], false),
            (["node1", "node2"], false),
            (["name", "friend"], false),
            (["user", "item"], false),
            (["from", "to"], true),
            (["source", "target"], true),
            (["from_id", "to_id"], true),
            (["payer", "payee"], true),
            (["buyer", "seller"], true),
        ];
        const WORDS: [&str; 7] = ["anna", "bruno", "carla", "dario", "elena", "franco", "gina"];
        let (names, directed) = rng.one_of(&NAMES);
        let mut names = names.to_vec();
        let count = match rng.once_in(6) {
            true => ABOVE_SAMPLE + rng.below(20),
            false => 1 + rng.below(8),
        };
        let are_texts = rng.one_of(&[
            [true; 2],
            [true; 2],
            [false; 2],
            [true, false],
            [false, true],
        ]);
        let node = |rng: &mut Rng, is_text: bool| match is_text {
            true => Cell::Text(rng.one_of(&WORDS).to_owned()),
            false => Cell::Integer(5 + rng.below(40)),
        };
        let mut rows: Vec<Vec<Cell>> = Vec::with_capacity(count);
        while rows.len() < count {
            let row: Vec<_> = are_texts.map(|is_text| node(rng, is_text)).into();
            // An edge from a node to itself is another subject.
            if row[0] != row[1] {
                rows.push(row);
            }
        }
        // Whole numbers that grow, under a blank name, are the numbers of rows for everyone. So the
        // sources are none.
        if !are_texts[0] {
            let first = rows[0].clone();
            rows.push(first);
        }
        let empty = rng.below(5);
        let from = rng.one_of(&[1, ABOVE_SAMPLE - 1]);
        let mut add = |name: &'static str, value: &dyn Fn(usize) -> Cell| {
            names.push(name);
            for (at, row) in rows.iter_mut().enumerate() {
                let is_empty = match empty {
                    0 => true,
                    1 => at < from,
                    2 => at % 3 == 0,
                    _ => false,
                };
                row.push(if is_empty { Cell::Empty } else { value(at) });
            }
        };
        match rng.below(5) {
            0 => add("note", &|at| Cell::Text(format!("n{at}"))),
            1 => add("amount", &|at| Cell::Number(format!("{at}.5"))),
            2 => add("times", &|at| Cell::Integer(at % 4 + 1)),
            _ => {}
        }
        let is_whole = rows.iter().all(|row| row.last() != Some(&Cell::Empty));
        let is_asked = names.len() > 2 && names[2] != "note" && is_whole && rng.once_in(2);
        Self {
            names,
            directed,
            rows,
            is_asked,
            is: Vec::new(),
        }
    }

    /// Whether the note of an option is true of it; `None` for one that is no condition.
    fn says(&self, note: &str) -> Option<bool> {
        let is_title = self.is.contains(&TITLE);
        match note {
            ROWS | LAST | TITLE | LAST_OR_TITLE | END | SECOND_END => Some(self.is.contains(&note)),
            "if the first line names the columns" => Some(!is_title),
            "if line 2 is an edge" | "its table starts on line 2" => Some(is_title),
            "if the first line is an edge" | "if line 2 names the columns" => Some(false),
            _ => None,
        }
    }

    /// Its edges, those of an undirected one from the smaller name.
    fn edges(&self) -> Vec<Edge> {
        let third = |row: &[Cell]| match self.is_asked {
            true => row[2].text(),
            false => String::new(),
        };
        let edge = |row: &Vec<Cell>| [row[0].text(), row[1].text(), third(row)];
        sorted(self.rows.iter().map(edge), self.directed)
    }

    /// The names of its rows.
    fn row_names(&mut self, rng: &mut Rng, of: RowNames) -> Vec<Cell> {
        self.is = vec![ROWS];
        let mut n = rng.below(2);
        (0..self.rows.len())
            .map(|at| {
                let cell = match of {
                    RowNames::Texts => Cell::Text(format!("r{}", at * 7 % 1009)),
                    _ => Cell::Integer(n),
                };
                n += 1 + usize::from(of == RowNames::Chosen) * rng.below(3);
                cell
            })
            .collect()
    }

    /// Its rows, each after its name.
    fn after(&self, names: &[Cell]) -> Vec<Vec<Cell>> {
        (names.iter().zip(&self.rows))
            .map(|(name, row)| [std::slice::from_ref(name), row].concat())
            .collect()
    }
}

fn sorted(edges: impl Iterator<Item = Edge>, directed: bool) -> Vec<Edge> {
    let mut edges: Vec<_> = edges
        .map(|mut edge| {
            if !directed {
                edge[..2].sort();
            }
            edge
        })
        .collect();
    edges.sort();
    edges
}

/// `rows` as lines, with `sep` between the cells, each text as `text` writes it.
fn lines(rows: &[Vec<Cell>], sep: &str, text: impl Fn(&Cell) -> String) -> String {
    let mut lines = String::new();
    for row in rows {
        let row: Vec<_> = row.iter().map(&text).collect();
        writeln!(lines, "{}", row.join(sep)).unwrap();
    }
    lines
}

fn words(names: &[&str]) -> Vec<Cell> {
    names.iter().map(|&name| Cell::Text(name.into())).collect()
}

/// `write.table()` of R, `write.csv()` with `is_csv`, whose header has a cell for the names of the
/// rows.
fn of_r(rng: &mut Rng, table: &mut Table, is_csv: bool) -> String {
    let quote = is_csv || !rng.once_in(3);
    let sep = if is_csv {
        ","
    } else {
        rng.one_of(&[" ", " ", "\t", ",", ";"])
    };
    let text = |cell: &Cell| match cell {
        Cell::Text(text) if quote => format!("\"{text}\""),
        // A missing text; one that is empty needs its quotes between blanks.
        Cell::Empty if quote => "\"\"".to_owned(),
        Cell::Empty if sep == " " => "NA".to_owned(),
        cell => cell.text(),
    };
    let mut names = words(&table.names);
    if rng.once_in(4) {
        return lines(&[vec![names], table.rows.clone()].concat(), sep, text);
    }
    let of = rng.one_of(&[RowNames::Numbers, RowNames::Chosen, RowNames::Texts]);
    // R writes the names of the rows as texts.
    let of_rows: Vec<_> = (table.row_names(rng, of).iter())
        .map(|name| Cell::Text(name.text()))
        .collect();
    if is_csv {
        names.insert(0, Cell::Text(String::new()));
    }
    lines(&[vec![names], table.after(&of_rows)].concat(), sep, text)
}

/// `to_csv()` of pandas; read and written once more, its index has the name `Unnamed: 0`.
fn of_to_csv(rng: &mut Rng, table: &mut Table) -> String {
    let sep = rng.one_of(&[",", ",", ";", "\t"]);
    let mut names = words(&table.names);
    if rng.once_in(4) {
        return lines(&[vec![names], table.rows.clone()].concat(), sep, Cell::text);
    }
    let of = rng.one_of(&[RowNames::Numbers, RowNames::Chosen, RowNames::Texts]);
    let mut rows = {
        let names = table.row_names(rng, of);
        table.after(&names)
    };
    match rng.below(4) {
        // `index_label=False`.
        0 => {}
        1 if of != RowNames::Texts => {
            names.insert(0, Cell::Text("Unnamed: 0".into()));
            if rng.once_in(2) {
                names[0] = Cell::Text("Unnamed: 0.1".into());
                names.insert(1, Cell::Text("Unnamed: 0".into()));
                rows.iter_mut()
                    .for_each(|row| row.insert(1, row[0].clone()));
            }
        }
        _ => names.insert(0, Cell::Empty),
    }
    lines(&[vec![names], rows].concat(), sep, Cell::text)
}

/// `to_string()` of pandas: every column is aligned at its end, and the index at its start.
fn of_to_string(rng: &mut Rng, table: &mut Table) -> String {
    let mut names = words(&table.names);
    let mut rows = table.rows.clone();
    let has_index = !rng.once_in(4);
    if has_index {
        let of = rng.one_of(&[RowNames::Numbers, RowNames::Chosen, RowNames::Texts]);
        rows = {
            let names = table.row_names(rng, of);
            table.after(&names)
        };
        names.insert(0, Cell::Empty);
    }
    let all: Vec<Vec<String>> = ([names].iter().chain(&rows))
        .enumerate()
        .map(|(line, row)| {
            let shown = |(at, cell): (usize, &Cell)| match cell {
                Cell::Empty if (line, at) != (0, 0) => "NaN".to_owned(),
                cell => cell.text(),
            };
            row.iter().enumerate().map(shown).collect()
        })
        .collect();
    let width = |at: usize| all.iter().map(|row| row[at].len()).max().unwrap();
    let widths: Vec<_> = (0..all[0].len()).map(width).collect();
    let mut text = String::new();
    for row in &all {
        for (at, (cell, width)) in row.iter().zip(&widths).enumerate() {
            match (at, has_index) {
                (0, true) => write!(text, "{cell:<width$}"),
                (0, false) => write!(text, " {cell:>width$}"),
                _ => write!(text, "  {cell:>width$}"),
            }
            .unwrap();
        }
        text.push('\n');
    }
    text
}

/// A sheet with a cell of its header that is blank, or that is merged with the one before: as the
/// sheet is saved, or as pandas names it. A column without a value may be between the two ends.
fn of_sheet(rng: &mut Rng, table: &mut Table) -> String {
    let sep = rng.one_of(&[",", ";", "\t"]);
    let mut names = words(&table.names);
    let mut rows = table.rows.clone();
    let blank = rng.below(names.len());
    let by_pandas = rng.once_in(2);
    let blank_name = |at: usize| match by_pandas {
        true => Cell::Text(format!("Unnamed: {at}")),
        false => Cell::Empty,
    };
    if rng.once_in(4) {
        let at = rng.below(2);
        names.insert(at, blank_name(at));
        rows.iter_mut().for_each(|row| row.insert(at, Cell::Empty));
    } else {
        names[blank] = blank_name(blank);
        // The name of one end alone says no direction.
        table.directed &= blank > 1;
        table.is = vec![END];
        table.is_asked &= blank != 2;
    }
    let text = lines(&[vec![names], rows].concat(), sep, Cell::text);
    if rng.once_in(2) {
        text.replace('\n', "\r\n")
    } else {
        text
    }
}

/// A program that writes a mark after each cell of a row, and not after the last name.
fn of_marks(rng: &mut Rng, table: &mut Table) -> String {
    let sep = rng.one_of(&[",", ";", "|"]);
    table.is = vec![LAST, LAST_OR_TITLE];
    let names = lines(&[words(&table.names)], sep, Cell::text);
    let rows = lines(&table.rows, sep, Cell::text);
    names + &rows.replace('\n', &format!("{sep}\n"))
}

/// A title of as many words as there are columns but one, over rows without names.
fn of_title(rng: &mut Rng, table: &mut Table) -> Option<String> {
    if table.names.len() < 3 {
        return None;
    }
    table.directed = false;
    table.is = vec![TITLE, LAST_OR_TITLE];
    table.is_asked = false;
    let sep = rng.one_of(&[" ", ","]);
    let title = "My network".replace(' ', sep);
    let text = |cell: &Cell| match cell {
        Cell::Empty => "NA".to_owned(),
        cell => cell.text(),
    };
    Some(format!("{title}\n{}", lines(&table.rows, sep, text)))
}

/// What a read of a table gives.
enum Outcome {
    Graph {
        directed: bool,
        edges: Vec<Edge>,
        /// Whether the first line was guessed to be a row.
        is_row: bool,
    },
    Refused(BuildError),
}

fn read(asked: &Asked) -> Outcome {
    let memory = Memory::from(Arc::new(Budget::new(BUDGET)));
    let prepared = match prepare(asked, &memory) {
        Ok(prepared) => prepared,
        Err(PrepareError::Read(e)) => return Outcome::Refused(e),
        Err(e) => panic!("{e:?}"),
    };
    let Reader::Text(text) = &prepared.reader else {
        panic!("no text");
    };
    let ids = |ids: &Ids| -> Vec<String> {
        match ids {
            Ids::Integer(ids) => ids.iter().map(u64::to_string).collect(),
            Ids::Signed(ids) => ids.iter().map(i64::to_string).collect(),
            Ids::String(ids) => (ids.iter())
                .map(|id| String::from_utf8(id.to_vec()).unwrap())
                .collect(),
        }
    };
    let edges = |batch: Batch| -> Vec<Edge> {
        let weights = batch
            .weight
            .map(|weights| weights.iter().map(f64::to_string).collect());
        let times = batch
            .time
            .map(|times| times.iter().map(i64::to_string).collect());
        let third: Option<Vec<String>> = weights.or(times);
        let third = third.unwrap_or_else(|| vec![String::new(); batch.source.len()]);
        (ids(&batch.source)
            .into_iter()
            .zip(ids(&batch.target))
            .zip(third))
        .map(|((source, target), third)| [source, target, third])
        .collect()
    };
    match text.read(edges) {
        Ok(out) => Outcome::Graph {
            directed: prepared.graph.directed,
            edges: sorted(out.batches.into_iter().flatten(), prepared.graph.directed),
            is_row: text.layout().first_line == FirstLine::Guessed
                && text.layout().header.is_none(),
        },
        Err(e) => Outcome::Refused(e.into()),
    }
}

/// What `asked` is with the options `command`; `None` where it is a phrase.
fn with(asked: &Asked, command: &str) -> Option<Asked> {
    let mut asked = asked.clone();
    let mut words = command.split(' ').peekable();
    words.peek().filter(|word| word.starts_with("--"))?;
    while let Some(option) = words.next() {
        let mut value = || words.next().unwrap().trim_matches('\'').to_owned();
        let text = &mut asked.text;
        match option {
            "--source" => text.source = Some(value()),
            "--target" => text.target = Some(value()),
            "--weight" => text.weight = Some(value()),
            "--time" => text.time = Some(value()),
            "--separator" => text.delimiter = Delimiter::named(&value()).unwrap(),
            "--skip-lines" => text.skip_lines = value().parse().unwrap(),
            "--header" => {
                text.header = match &*value() {
                    "yes" => Header::Present,
                    _ => Header::Absent,
                }
            }
            "--ids" => {
                text.ids = match &*value() {
                    "string" => IdType::String,
                    other => panic!("{other}"),
                }
            }
            "--skip-invalid" => text.on_invalid = OnInvalid::Skip,
            "--directed" => asked.directed = Some(true),
            "--undirected" => asked.directed = Some(false),
            other => panic!("{other} of {command}"),
        }
    }
    Some(asked)
}

/// Follows every option of every refusal, from the read that is `asked` for. Returns whether that
/// read gives the graph.
fn follow(asked: &Asked, table: &Table, said: &str) -> bool {
    match read(asked) {
        Outcome::Graph {
            directed,
            mut edges,
            is_row,
        } => {
            if is_row {
                // Words between blanks are taken for a row, and the summary says that it is a guess.
                let names = sorted(
                    [[
                        table.names[0].to_owned(),
                        table.names[1].to_owned(),
                        String::new(),
                    ]]
                    .into_iter(),
                    directed,
                );
                if let Some(at) = edges.iter().position(|edge| *edge == names[0]) {
                    edges.remove(at);
                }
            }
            // A graph that nothing says to be directed is the graph of the pairs.
            assert_eq!(
                (
                    directed || is_row,
                    sorted(edges.into_iter(), table.directed)
                ),
                (table.directed || is_row, table.edges()),
                "{said}"
            );
            true
        }
        Outcome::Refused(e) => {
            let message = invalid_input(&e, asked, BUDGET);
            let message = message.unwrap_or_else(|| panic!("{said}: {e:?}"));
            let ways = message.ways;
            let answers: Vec<_> = ways.iter().map(|way| table.says(&way.note)).collect();
            let is_open = answers.iter().any(Option::is_some);
            assert!(!is_open || answers.contains(&Some(true)), "{said}{ways:?}");
            for (way, _) in ways
                .iter()
                .zip(answers)
                .filter(|(_, is)| *is != Some(false))
            {
                if let Some(next) = with(asked, &way.command) {
                    follow(
                        &next,
                        table,
                        &format!("{said}{} ({})\n", way.command, way.note),
                    );
                }
            }
            false
        }
    }
}

/// Each table of [`Table::new`] by each of the writers.
#[test]
fn a_table_gives_its_graph_or_a_refusal_whatever_program_wrote_its_first_line() {
    const WRITERS: [&str; 7] = [
        "write.table",
        "write.csv",
        "to_csv",
        "to_string",
        "a sheet",
        "marks",
        "a title",
    ];
    const TITLE_WRITER: usize = WRITERS.len() - 1;
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("headers");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("table.csv");
    let mut rng = Rng(SplitMix64::new(0x0984));
    let mut read = [(0, 0); WRITERS.len()];
    for case in 0..4_200 {
        let writer = case % WRITERS.len();
        let mut table = Table::new(&mut rng);
        let text = match writer {
            0 | 1 => Some(of_r(&mut rng, &mut table, writer == 1)),
            2 => Some(of_to_csv(&mut rng, &mut table)),
            3 => Some(of_to_string(&mut rng, &mut table)),
            4 => Some(of_sheet(&mut rng, &mut table)),
            5 => Some(of_marks(&mut rng, &mut table)),
            _ => of_title(&mut rng, &mut table),
        };
        let Some(text) = text else { continue };
        fs::write(&path, &text).unwrap();
        let mut asked = Asked {
            path: path.clone(),
            ..Asked::default()
        };
        if table.is_asked {
            let name = Some(table.names[2].to_owned());
            match table.names[2] {
                "amount" => asked.text.weight = name,
                _ => asked.text.time = name,
            }
        }
        let start: String = text
            .lines()
            .take(9)
            .map(|line| format!("{line}\n"))
            .collect();
        let is_read = follow(
            &asked,
            &table,
            &format!("{case}, {}:\n{start}", WRITERS[writer]),
        );
        read[writer].0 += usize::from(is_read);
        read[writer].1 += 1;
    }
    // A title over rows has the form of a header, and is always refused. The others are read, but
    // for those of another form too.
    for (writer, (read, of)) in WRITERS.iter().zip(read).take(TITLE_WRITER) {
        assert!(2 * read > of, "{writer}: {read} of {of}");
    }
}
