// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Tables of known edges whose first line leaves a column without a name. They are made by their
//! form and not by the program that writes them: the column is at any place, its cell of the header
//! is blank, has the name that pandas gives it, or is missing, and it has values of each kind. The
//! programs are rows of the same space, each with the forms that it writes.
//!
//! The source of truth is the list of the edges that each table is written from, and what its maker
//! meant each column to be. A read gives that graph, with its direction, or a refusal. Of the
//! options of a refusal that say a condition, one is true of the table, and it gives that graph. An
//! option whose condition is not true is not followed: it is the option of another table that has
//! the same bytes. No other graph is ever made.
//!
//! A form is left out where the same bytes are the table of a program, which the rule reads, and
//! where the question is another one: which mark separates the columns, or whether the first line
//! is a header. Each such place has a line that says which.

use std::collections::BTreeMap;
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

/// What a column is to the maker of its table.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Role {
    Source,
    Target,
    /// A weight, a time or a note.
    Third,
    /// The names or the numbers of the rows, or any other values: no end of an edge.
    Aside,
}

/// What the first line has for a column.
#[derive(Clone, Debug, PartialEq)]
enum Name {
    Word(&'static str),
    /// A cell with nothing in it.
    Blank,
    /// What pandas calls a blank cell when it writes the table again.
    Unnamed(String),
    /// No cell: the first line has one name fewer than each row has fields.
    Missing,
}

impl Name {
    /// What it is, in the form of a table.
    fn form(&self) -> &'static str {
        match self {
            Self::Word(_) => "a name",
            Self::Blank => "a blank cell",
            Self::Unnamed(_) => "Unnamed: N",
            Self::Missing => "no cell",
        }
    }
}

/// The values of a column that is no end of an edge.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Values {
    /// 0, 1, 2, or from 1.
    Counting,
    /// Whole numbers that grow, as the rows that were chosen of a longer table have: `3 7 9`.
    Chosen,
    /// Whole numbers without a repeat and without order, as the rows of a sorted table have.
    Unordered,
    /// Whole numbers, two rows of each.
    Repeated,
    /// Words, each once.
    Texts,
    /// Numbers with a fraction.
    Fractions,
    /// Words in some rows: not in one of three, not in the first, or in none that the layout is
    /// settled from.
    PartlyEmpty,
    Empty,
}

impl Values {
    const ALL: [Self; 8] = [
        Self::Counting,
        Self::Chosen,
        Self::Unordered,
        Self::Repeated,
        Self::Texts,
        Self::Fractions,
        Self::PartlyEmpty,
        Self::Empty,
    ];

    /// Those of the names of rows: a row has a name, and no two have the same one in R, which
    /// `read.table` asks too.
    const OF_ROWS: [Self; 4] = [Self::Counting, Self::Chosen, Self::Unordered, Self::Texts];

    fn cells(self, rng: &mut Rng, rows: usize) -> Vec<Cell> {
        let mut unordered: Vec<usize> = (0..rows).map(|at| 3 + 7 * at).collect();
        for at in (1..rows).rev() {
            unordered.swap(at, rng.below(at + 1));
        }
        let mut chosen = rng.below(2);
        let empty_before = rng.one_of(&[0, 1, ABOVE_SAMPLE - 1]);
        let first = rng.below(2);
        (0..rows)
            .map(|at| match self {
                Self::Counting => Cell::Integer(first + at),
                Self::Chosen => {
                    chosen += 1 + rng.below(3);
                    Cell::Integer(chosen - 1)
                }
                Self::Unordered => Cell::Integer(unordered[at]),
                Self::Repeated => Cell::Integer(7 + at / 2),
                Self::Texts => Cell::Text(format!("r{}", at * 7 % 1009)),
                Self::Fractions => Cell::Number(format!("{at}.5")),
                Self::PartlyEmpty if at < empty_before || empty_before == 0 && at % 3 == 0 => {
                    Cell::Empty
                }
                Self::PartlyEmpty => Cell::Text(format!("n{at}")),
                Self::Empty => Cell::Empty,
            })
            .collect()
    }
}

#[derive(Clone, Debug)]
struct Column {
    role: Role,
    name: Name,
    cells: Vec<Cell>,
}

impl Column {
    fn has_name(&self) -> bool {
        matches!(self.name, Name::Word(_))
    }

    fn is_end(&self) -> bool {
        matches!(self.role, Role::Source | Role::Target)
    }
}

/// A table of edges, and what its maker meant.
struct Table {
    columns: Vec<Column>,
    directed: bool,
    /// Whether the third column is asked for, by its name, as what it holds.
    is_asked: bool,
    /// Whether a title is in the place of the names.
    is_title: bool,
    /// Whether the rule promises to read it: each column has a name, or the one without counts from
    /// 0 or 1 before all the names.
    is_usual: bool,
    /// The form, for the report of a failure.
    form: String,
}

impl Table {
    /// The edges and, in half of the tables, a third column. `with_blanks` where a word may have a
    /// blank in it.
    fn new(rng: &mut Rng, with_blanks: bool) -> Self {
        const NAMES: [([&str; 2], bool); 12] = [
            (["who", "whom"], false),
            (["V1", "V2"], false),
            (["a", "b"], false),
            (["node1", "node2"], false),
            (["name", "friend"], false),
            (["user", "item"], false),
            (["Person 1", "Person 2"], false),
            (["from", "to"], true),
            (["source", "target"], true),
            (["from_id", "to_id"], true),
            (["payer", "payee"], true),
            (["buyer", "seller"], true),
        ];
        const WORDS: [&str; 9] = [
            "anna", "bruno", "carla", "dario", "elena", "franco", "gina", "de luca", "van dam",
        ];
        let (names, directed) = loop {
            let names = rng.one_of(&NAMES);
            if with_blanks || !names.0[0].contains(' ') {
                break names;
            }
        };
        // Which mark separates the columns is another question: where the first line and the rows
        // have as many blanks, blanks may be it. So the blanks are in the names of the columns or
        // in those of the nodes, and not in both.
        let in_nodes = with_blanks && !names[0].contains(' ');
        let words = &WORDS[..WORDS.len() - 2 * usize::from(!in_nodes)];
        let rows = match rng.once_in(6) {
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
        // Whole numbers from 5: a first column that counts from 0 or 1 is the index of pandas, also
        // where its maker meant nodes.
        let node = |rng: &mut Rng, is_text: bool| match is_text {
            true => Cell::Text(rng.one_of(words).to_owned()),
            false => Cell::Integer(5 + rng.below(40)),
        };
        let mut ends = [Vec::with_capacity(rows), Vec::with_capacity(rows)];
        while ends[0].len() < rows {
            let [source, target] = are_texts.map(|is_text| node(rng, is_text));
            // An edge from a node to itself is another subject.
            if source != target {
                ends[0].push(source);
                ends[1].push(target);
            }
        }
        let column = |role, name, cells| Column {
            role,
            name: Name::Word(name),
            cells,
        };
        let [sources, targets] = ends;
        let mut columns = vec![
            column(Role::Source, names[0], sources),
            column(Role::Target, names[1], targets),
        ];
        let empty = rng.below(5);
        let from = rng.one_of(&[1, ABOVE_SAMPLE - 1]);
        let third = |value: &dyn Fn(usize) -> Cell| -> Vec<Cell> {
            (0..rows)
                .map(|at| {
                    let is_empty = match empty {
                        0 => true,
                        1 => at < from,
                        2 => at % 3 == 0,
                        _ => false,
                    };
                    if is_empty { Cell::Empty } else { value(at) }
                })
                .collect()
        };
        match rng.below(5) {
            0 => columns.push(column(
                Role::Third,
                "note",
                third(&|at| Cell::Text(format!("n{at}"))),
            )),
            1 => columns.push(column(
                Role::Third,
                "amount",
                third(&|at| Cell::Number(format!("{at}.5"))),
            )),
            2 => columns.push(column(
                Role::Third,
                "times",
                third(&|at| Cell::Integer(at % 4 + 1)),
            )),
            _ => {}
        }
        let is_asked = columns.get(2).is_some_and(|third| {
            third.name != Name::Word("note") && !third.cells.contains(&Cell::Empty)
        }) && rng.once_in(2);
        Self {
            columns,
            directed,
            is_asked,
            is_title: false,
            is_usual: true,
            form: "each column has a name".to_owned(),
        }
    }

    fn rows(&self) -> usize {
        self.columns[0].cells.len()
    }

    /// Puts a column of its own at the place `at`, which is no end of an edge.
    fn put_aside(&mut self, rng: &mut Rng, at: usize, name: Name, values: Values) {
        let cells = values.cells(rng, self.rows());
        self.form = format!("{values:?} in column {}, under {}", at + 1, name.form());
        self.is_usual = at == 0 && values == Values::Counting && name != Name::Missing;
        let role = Role::Aside;
        self.columns.insert(at, Column { role, name, cells });
    }

    /// Takes the name of the column `at` away, which stays what it is.
    fn leave_without_name(&mut self, at: usize, name: Name) {
        self.form = format!("the {:?} under {}", self.columns[at].role, name.form());
        self.is_usual = false;
        self.columns[at].name = name;
        // The name of one end alone says no direction, and a column without a name is not asked
        // for by it.
        self.directed &= !self.columns[at].is_end();
        self.is_asked &= self.columns[at].role != Role::Third;
        // Whole numbers without a repeat, before all the names and two columns of text, are the
        // index of a table that was sorted before `to_csv()` wrote it, also where its maker meant
        // nodes. So one is there twice.
        let is_text = |column: Option<&Column>| {
            column.is_some_and(|column| matches!(column.cells[0], Cell::Text(_) | Cell::Empty))
        };
        if at == 0 && is_text(self.columns.get(1)) && is_text(self.columns.get(2)) {
            self.repeat_first_row();
        }
    }

    fn repeat_first_row(&mut self) {
        for column in &mut self.columns {
            column.cells.push(column.cells[0].clone());
        }
    }

    /// Whether the note of an option is true of it; `None` for one that is no condition.
    fn says(&self, note: &str) -> Option<bool> {
        let last = self.columns.last().unwrap();
        let lacks_last = last.name == Name::Missing && self.columns.len() > 1;
        let has_nodes = |words: &str, are_there: bool| {
            let place: usize = note
                .strip_prefix("if column ")?
                .strip_suffix(words)?
                .parse()
                .ok()?;
            Some(self.columns.get(place - 1)?.is_end() == are_there)
        };
        Some(match note {
            ROWS => !self.columns[0].has_name() && !self.columns[0].is_end() && !self.is_title,
            LAST => lacks_last,
            TITLE => self.is_title,
            LAST_OR_TITLE => lacks_last || self.is_title,
            "if the first line names the columns" => !self.is_title,
            "if line 2 is an edge" | "its table starts on line 2" => self.is_title,
            "if the first line is an edge" | "if line 2 names the columns" => false,
            _ => {
                return has_nodes(" has nodes", true).or_else(|| has_nodes(" has no nodes", false));
            }
        })
    }

    fn column(&self, role: Role) -> Option<&Column> {
        self.columns.iter().find(|column| column.role == role)
    }

    /// Its edges, those of an undirected one from the smaller name.
    fn edges(&self) -> Vec<Edge> {
        let [sources, targets] =
            [Role::Source, Role::Target].map(|role| self.column(role).unwrap());
        let third = self.column(Role::Third).filter(|_| self.is_asked);
        let edge = |at: usize| {
            let third = third.map(|third| third.cells[at].text());
            [
                sources.cells[at].text(),
                targets.cells[at].text(),
                third.unwrap_or_default(),
            ]
        };
        sorted((0..self.rows()).map(edge), self.directed)
    }

    /// Its lines, with `sep` between the cells; each text and each name is in quotes where `quote`.
    fn written(&self, sep: &str, quote: bool) -> String {
        let in_quotes = |text: &str| match quote {
            true => format!("\"{text}\""),
            false => text.to_owned(),
        };
        let names = self.columns.iter().filter_map(|column| match &column.name {
            Name::Word(word) => Some(in_quotes(word)),
            Name::Blank => Some(in_quotes("")),
            Name::Unnamed(name) => Some(in_quotes(name)),
            Name::Missing => None,
        });
        let mut lines = names.collect::<Vec<_>>().join(sep) + "\n";
        for at in 0..self.rows() {
            let cell = |column: &Column| match &column.cells[at] {
                Cell::Text(text) => in_quotes(text),
                // A text that is missing; one that is empty needs its quotes between blanks.
                Cell::Empty if quote => "\"\"".to_owned(),
                Cell::Empty if sep == " " => "NA".to_owned(),
                cell => cell.text(),
            };
            let row: Vec<_> = self.columns.iter().map(cell).collect();
            writeln!(lines, "{}", row.join(sep)).unwrap();
        }
        lines
    }

    /// Its lines as `to_string()` of pandas and `print()` of R write them: every column is aligned
    /// at its end, and the index, a first column without a name, at its start.
    fn aligned(&self) -> String {
        let has_index = self.columns[0].name == Name::Missing;
        let column = |column: &Column| -> Vec<String> {
            let name = match &column.name {
                Name::Word(word) => (*word).to_owned(),
                _ => String::new(),
            };
            let cells = column.cells.iter().map(|cell| match cell {
                Cell::Empty => "NaN".to_owned(),
                cell => cell.text(),
            });
            [name].into_iter().chain(cells).collect()
        };
        let columns: Vec<_> = self.columns.iter().map(column).collect();
        let mut text = String::new();
        for line in 0..=self.rows() {
            for (at, column) in columns.iter().enumerate() {
                let width = column.iter().map(String::len).max().unwrap();
                let cell = &column[line];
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

fn unnamed(at: usize) -> Name {
    Name::Unnamed(format!("Unnamed: {at}"))
}

/// A cell of the header that is blank, as a sheet saves it or as pandas names it.
fn blank(rng: &mut Rng, at: usize) -> Name {
    match rng.once_in(2) {
        true => unnamed(at),
        false => Name::Blank,
    }
}

/// `write.table()` of R, and `write.csv()` with `is_csv`, whose header has a cell for the names of
/// the rows.
fn of_r(rng: &mut Rng, is_csv: bool) -> (Table, String) {
    let quote = is_csv || !rng.once_in(3);
    let sep = match is_csv {
        true => ",",
        false => rng.one_of(&[" ", " ", "\t", ",", ";"]),
    };
    // Between blanks, a word with a blank in it is two fields to every reader, but in quotes.
    let mut table = Table::new(rng, quote || sep != " ");
    if !rng.once_in(4) {
        let of = rng.one_of(&[Values::Counting, Values::Chosen, Values::Texts]);
        let name = if is_csv { Name::Blank } else { Name::Missing };
        table.put_aside(rng, 0, name, of);
        // R writes the names of the rows as texts.
        for cell in &mut table.columns[0].cells {
            *cell = Cell::Text(cell.text());
        }
        // Rows that count under a header with a cell for each column are read; without that cell,
        // the other signs say whether they are.
        table.is_usual &= is_csv;
    }
    let text = table.written(sep, quote);
    (table, text)
}

/// `to_csv()` of pandas: its index has a blank name, none with `index_label=False`, and
/// `Unnamed: 0` once the table was read and written again.
fn of_to_csv(rng: &mut Rng) -> (Table, String) {
    let sep = rng.one_of(&[",", ",", ";", "\t"]);
    let mut table = Table::new(rng, true);
    if !rng.once_in(4) {
        let of = rng.one_of(&Values::OF_ROWS);
        let name = match rng.below(4) {
            0 => Name::Missing,
            1 => unnamed(0),
            _ => Name::Blank,
        };
        let again = name == unnamed(0) && rng.once_in(2);
        table.put_aside(rng, 0, name, of);
        if again {
            let mut index = table.columns[0].clone();
            index.name = Name::Unnamed("Unnamed: 0.1".to_owned());
            table.columns.insert(0, index);
        }
    }
    let text = table.written(sep, false);
    (table, text)
}

/// `to_string()` of pandas. Its index may repeat: the blanks of the first line say where it is.
fn of_to_string(rng: &mut Rng) -> (Table, String) {
    let mut table = Table::new(rng, false);
    if !rng.once_in(4) {
        let of = rng.one_of(&[
            Values::Counting,
            Values::Chosen,
            Values::Unordered,
            Values::Repeated,
            Values::Texts,
        ]);
        table.put_aside(rng, 0, Name::Missing, of);
    }
    let text = table.aligned();
    (table, text)
}

/// A sheet with a cell of its header that is blank, or that is merged with the one before: over a
/// column of nodes, over one without a value, or over one that nobody named between the two ends,
/// a count, a mark or a relation.
fn of_sheet(rng: &mut Rng) -> (Table, String) {
    let sep = rng.one_of(&[",", ";", "\t"]);
    let mut table = Table::new(rng, true);
    match rng.below(4) {
        0 => {
            let at = rng.below(2);
            let name = blank(rng, at);
            table.put_aside(rng, at, name, Values::Empty);
        }
        1 => {
            let of = rng.one_of(&[Values::Repeated, Values::Unordered, Values::Texts]);
            let name = blank(rng, 1);
            table.put_aside(rng, 1, name, of);
        }
        _ => {
            let at = rng.below(table.columns.len());
            let name = blank(rng, at);
            table.leave_without_name(at, name);
        }
    }
    let text = table.written(sep, false);
    let text = match rng.once_in(2) {
        true => text.replace('\n', "\r\n"),
        false => text,
    };
    (table, text)
}

/// A program that writes a mark after each cell of a row, and not after the last name.
fn of_marks(rng: &mut Rng) -> (Table, String) {
    let sep = rng.one_of(&[",", ";", "|"]);
    let mut table = Table::new(rng, true);
    let last = table.columns.len();
    table.put_aside(rng, last, Name::Missing, Values::Empty);
    let text = table.written(sep, false);
    (table, text)
}

/// A title of as many words as there are columns but one, over rows without names.
fn of_title(rng: &mut Rng) -> Option<(Table, String)> {
    let sep = rng.one_of(&[" ", ","]);
    let mut table = Table::new(rng, sep != " ");
    if table.columns.len() < 3 {
        return None;
    }
    (table.directed, table.is_asked, table.is_title) = (false, false, true);
    table.is_usual = false;
    table.form = "a title".to_owned();
    let title = "My network".replace(' ', sep);
    let rows = table.written(sep, false);
    let rows = rows.split_once('\n').unwrap().1;
    let text = format!("{title}\n{rows}");
    Some((table, text))
}

/// `to_csv()` of a table whose index has two levels: a group, and a number in it.
fn of_two_levels(rng: &mut Rng) -> (Table, String) {
    let sep = rng.one_of(&[",", ";", "\t"]);
    let mut table = Table::new(rng, true);
    let by_pandas = rng.once_in(2);
    let name = |at: usize| match by_pandas {
        true => unnamed(at),
        false => Name::Blank,
    };
    let in_group = 1 + rng.below(3);
    let groups_are_texts = rng.once_in(2);
    table.put_aside(rng, 0, name(1), Values::Empty);
    table.put_aside(rng, 0, name(0), Values::Empty);
    for at in 0..table.rows() {
        let group = at / in_group;
        table.columns[0].cells[at] = match groups_are_texts {
            true => Cell::Text(format!("g{group}")),
            false => Cell::Integer(10 * group),
        };
        table.columns[1].cells[at] = Cell::Integer(at % in_group);
    }
    table.is_usual = false;
    table.form = format!("an index of two levels, under {}", name(0).form());
    let text = table.written(sep, false);
    (table, text)
}

/// Any form of the space: the column without a name at any place, as a column of its own with
/// values of each kind or over a column of the edges, by each name, with and without quotes,
/// between each separator. `None` for a form that is left out. A table has one such column, or the
/// two of an index ([`of_two_levels`], [`of_to_csv`]). With two of which one is an end, the pair
/// that its maker meant may be neither of the two that the refusal offers: the way is then `give
/// each column a name`, which this test cannot follow.
fn of_any_form(rng: &mut Rng) -> Option<(Table, String)> {
    let quote = rng.once_in(3);
    let sep = rng.one_of(&[",", ",", ";", "\t", "|", " "]);
    // Between blanks, a cell that is blank is no field, `Unnamed: 0` is two, and so is a word with
    // a blank in it: only a name that is missing can be written there, without quotes.
    let between_blanks = sep == " " && !quote;
    let mut table = Table::new(rng, !between_blanks);
    let columns = table.columns.len();
    let name = |rng: &mut Rng, at: usize, is_aside: bool| {
        // A name is missing at one end of the first line, and that line still has two names. One
        // that lacks the name of its first end has its names over the wrong columns.
        let may_miss = is_aside && at == 0 || at == columns && is_aside || at == 2 && !is_aside;
        match (may_miss && rng.once_in(2), sep) {
            (true, _) => Some(Name::Missing),
            (false, " ") if !quote => None,
            // An empty cell in quotes, in a first line of words between blanks, is guessed to be
            // of a row, and no header: what the first line is, is another question than what a
            // column is.
            (false, " ") => Some(unnamed(at)),
            (false, _) => Some(blank(rng, at)),
        }
    };
    let source_is_text = matches!(table.columns[0].cells[0], Cell::Text(_));
    let is_aside = rng.once_in(2);
    let at = rng.below(columns + usize::from(is_aside));
    let name = name(&mut *rng, at, is_aside)?;
    let lacks_last = name == Name::Missing && at > 0;
    if is_aside {
        let of = match (&name, at) {
            (Name::Missing, 0) => rng.one_of(&Values::OF_ROWS),
            _ => rng.one_of(&Values::ALL),
        };
        table.put_aside(rng, at, name, of);
    } else {
        // R writes an empty name in quotes over the names of the rows, each in quotes:
        // `write.csv()`. A blank cell over nodes of text has the same bytes where every text is in
        // quotes.
        if at == 0 && quote && source_is_text && name == Name::Blank {
            return None;
        }
        table.leave_without_name(at, name);
    }
    // R writes the names of the rows in quotes under names in quotes, has no two rows of one name,
    // and its tables have two ends alike after those names: `write.table()`. So a source of text
    // is there twice where the last name is missing before such ends.
    let is_text = |column: &Column| {
        column
            .cells
            .iter()
            .find(|cell| **cell != Cell::Empty)
            .map(|cell| matches!(cell, Cell::Text(_)))
    };
    let are_alike = |table: &Table| {
        let [target, third] = [1, 2].map(|at| is_text(&table.columns[at]));
        target.is_some() && target == third
    };
    if lacks_last && quote && source_is_text && are_alike(&table) {
        table.repeat_first_row();
    }
    let text = table.written(sep, quote);
    Some((table, text))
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
/// read gives the graph, or what is wrong, after what was `said`.
fn follow(asked: &Asked, table: &Table, said: &str) -> Result<bool, String> {
    match read(asked) {
        Outcome::Graph {
            directed,
            mut edges,
            is_row,
        } => {
            if is_row {
                // Words between blanks are taken for a row, and the summary says that it is a guess.
                let [source, target] = [Role::Source, Role::Target].map(|role| {
                    match table.column(role).unwrap().name {
                        Name::Word(name) => name.to_owned(),
                        _ => String::new(),
                    }
                });
                let names = sorted([[source, target, String::new()]].into_iter(), directed);
                if let Some(at) = edges.iter().position(|edge| *edge == names[0]) {
                    edges.remove(at);
                }
            }
            // A graph that nothing says to be directed is the graph of the pairs.
            let found = (
                directed || is_row,
                sorted(edges.into_iter(), table.directed),
            );
            let meant = (table.directed || is_row, table.edges());
            if found == meant {
                Ok(true)
            } else {
                let show = |(directed, edges): &(bool, Vec<Edge>)| {
                    let first: Vec<_> = edges.iter().take(3).map(|edge| edge.join(">")).collect();
                    format!(
                        "directed {directed}, {} edges: {}",
                        edges.len(),
                        first.join(" ")
                    )
                };
                Err(format!(
                    "{said}another graph: {}\n     and not: {}\n",
                    show(&found),
                    show(&meant)
                ))
            }
        }
        Outcome::Refused(e) => {
            let message = invalid_input(&e, asked, BUDGET);
            let message = message.ok_or_else(|| format!("{said}no message: {e:?}\n"))?;
            let ways = message.ways;
            let answers: Vec<_> = ways.iter().map(|way| table.says(&way.note)).collect();
            let is_open = answers.iter().any(Option::is_some);
            if is_open && !answers.contains(&Some(true)) {
                let offered: Vec<_> = ways.iter().map(|way| &*way.note).collect();
                return Err(format!("{said}no option is true: {offered:?}\n"));
            }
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
                    )?;
                }
            }
            Ok(false)
        }
    }
}

/// Each row of the space, with tables of every form that it holds: the graph of the maker, or a
/// refusal whose true option gives it. A table that the rule promises to read is read.
#[test]
fn a_table_gives_its_graph_or_a_refusal_whatever_its_column_without_a_name_is() {
    const SPACE: [&str; 9] = [
        "write.table",
        "write.csv",
        "to_csv",
        "to_string",
        "a sheet",
        "marks",
        "a title",
        "an index of two levels",
        "any form",
    ];
    /// The rows that are the defaults of a program: more than half of each is read.
    const PROGRAMS: usize = 4;
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("headers");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("table.csv");
    let mut rng = Rng(SplitMix64::new(0x0984));
    let mut read = [(0, 0); SPACE.len()];
    // The tables that are wrong, by their row and their form: how many, and the first.
    let mut wrong: BTreeMap<(usize, String), (usize, String)> = BTreeMap::new();
    for case in 0..9_000 {
        // Half of the tables are of any form.
        let row = match case % 2 {
            0 => SPACE.len() - 1,
            _ => case / 2 % (SPACE.len() - 1),
        };
        let made = match row {
            0 | 1 => Some(of_r(&mut rng, row == 1)),
            2 => Some(of_to_csv(&mut rng)),
            3 => Some(of_to_string(&mut rng)),
            4 => Some(of_sheet(&mut rng)),
            5 => Some(of_marks(&mut rng)),
            6 => of_title(&mut rng),
            7 => Some(of_two_levels(&mut rng)),
            _ => of_any_form(&mut rng),
        };
        let Some((table, text)) = made else { continue };
        fs::write(&path, &text).unwrap();
        let mut asked = Asked {
            path: path.clone(),
            ..Asked::default()
        };
        if table.is_asked
            && let Some(Name::Word(name)) = table.column(Role::Third).map(|third| &third.name)
        {
            let asked_for = Some((*name).to_owned());
            match *name {
                "amount" => asked.text.weight = asked_for,
                _ => asked.text.time = asked_for,
            }
        }
        let start: String = text
            .lines()
            .take(9)
            .map(|line| format!("{line}\n"))
            .collect();
        let said = format!("{case}, {}, {}:\n{start}", SPACE[row], table.form);
        let found = match follow(&asked, &table, &said) {
            Ok(is_read) if is_read || !table.is_usual => {
                read[row].0 += usize::from(is_read);
                read[row].1 += 1;
                continue;
            }
            Ok(_) => format!("{said}refused, and the rule promises to read it\n"),
            Err(found) => found,
        };
        wrong.entry((row, table.form)).or_insert((0, found)).0 += 1;
    }
    let mut report = String::new();
    for ((row, form), (tables, first)) in &wrong {
        writeln!(
            report,
            "{}, {form}: {tables} tables. The first: {first}",
            SPACE[*row]
        )
        .unwrap();
    }
    assert!(report.is_empty(), "{report}");
    for (name, (read, of)) in SPACE.iter().zip(read).take(PROGRAMS) {
        assert!(2 * read > of, "{name}: {read} of {of}");
    }
}
