// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Tables of known edges whose first line leaves a column without a name. They are made by their
//! form and not by the program that writes them: the column is at any place, its cell of the header
//! is blank, has the name that pandas gives it, or is missing, and it has values of each kind. The
//! programs are rows of the same space, each with the forms that it writes.
//!
//! One table of three has two types of node, and an edge is then of a node of each: whether its two
//! ends are alike says nothing. The types have the names of its columns, or others.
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
//!
//! A second test has no model of a program and none of a maker: it puts columns without a name
//! into any table whose columns have a name each, and the source of truth is the read of that
//! table.
//!
//! A third has a table of many columns, whose names are longer than anyone types.

use std::collections::BTreeMap;
use std::fmt::Write;
use std::fs;
use std::path::Path;
use std::sync::Arc;

use everygraph_core::{Budget, Memory};
use everygraph_fixtures::command::words;
use everygraph_host::build::{Asked, PrepareError, Reader, prepare};
use everygraph_host::message::{Way, invalid_input};
use everygraph_ingest::build::BuildError;
use everygraph_ingest::text::{
    Batch, Decimal, Delimiter, FirstLine, Header, IdType, Ids, OnInvalid, TextError,
};
use everygraph_oracle::rng::SplitMix64;

/// What an option for a column without a name says of the table.
const ROWS: &str = "if the first field of each row is its name";
const FIRST: &str = "if column 1 numbers or names the rows";
const LAST: &str = "if the last column has no name";
const LAST_OR_TITLE: &str = "if it is a title, or the last column has no name";
/// The same, where line 2 may name the columns.
const OVER_AN_EDGE: &str = "if it is a title, or the last column has no name and line 2 is an edge";
const HEADER: &str = "if line 1 names the columns";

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

/// Its source, its target, and its weight or its time where one is asked for. In a table of two
/// types of node each end is `type:identifier`.
type Edge = [String; 3];

/// The two types of node that a call gives, in one of three: names that no column has, those of the
/// two columns `names`, or one of each, in either order.
fn types(rng: &mut Rng, names: [&'static str; 2]) -> Option<[&'static str; 2]> {
    if !rng.once_in(3) {
        return None;
    }
    let [source, target] = names;
    let [first, second] = rng.one_of(&[
        ["reader", "book"],
        ["reader", "book"],
        [source, target],
        [source, "book"],
        ["reader", target],
    ]);
    Some(match rng.once_in(3) {
        true => [second, first],
        false => [first, second],
    })
}

/// An edge between two nodes of these types.
fn typed([source, target, third]: Edge, types: Option<[&str; 2]>) -> Edge {
    match types {
        Some([of_source, of_target]) => [
            format!("{of_source}:{source}"),
            format!("{of_target}:{target}"),
            third,
        ],
        None => [source, target, third],
    }
}

/// The same edge without the types of its ends.
fn untyped([source, target, third]: Edge) -> Edge {
    let id = |end: String| {
        end.split_once(':')
            .map_or(end.clone(), |(_, id)| id.to_owned())
    };
    [id(source), id(target), third]
}

/// A cell of a table.
#[derive(Clone, Debug, PartialEq)]
enum Cell {
    Text(String),
    Integer(usize),
    Number(String),
    Date(String),
    /// No value.
    Empty,
}

impl Cell {
    fn text(&self) -> String {
        match self {
            Self::Text(text) | Self::Number(text) | Self::Date(text) => text.clone(),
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
    /// The types of node that the call gives.
    types: Option<[&'static str; 2]>,
    directed: bool,
    /// Whether the third column is asked for, by its name, as what it holds.
    is_asked: bool,
    /// Whether a title is in the place of the names.
    is_title: bool,
    /// Whether the rule promises to read it: each column has a name, or the one without counts from
    /// 0 or 1 before all the names; and no type has the name of the column of the other end alone.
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
            types: types(rng, names),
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
        let has_nodes = |at: usize| self.columns.get(at).is_some_and(Column::is_end);
        // Which mark separates the columns is another question.
        if let Some((_, table)) = note.split_once(" separates its columns and ") {
            return self.says(&format!("if {table}"));
        }
        if let Some((of_line, of_columns)) = two_of(note) {
            return Some(self.says(of_line)? && self.says(&of_columns)?);
        }
        Some(match note {
            ROWS | FIRST => {
                !self.columns[0].has_name() && !self.columns[0].is_end() && !self.is_title
            }
            LAST => lacks_last,
            LAST_OR_TITLE | OVER_AN_EDGE => lacks_last || self.is_title,
            HEADER => !self.is_title,
            "if line 2 is an edge" | "its table starts on line 2" => self.is_title,
            "if line 1 is an edge" | "if line 2 names the columns" => false,
            _ => holds(note, &self.columns, has_nodes)?,
        })
    }

    fn column(&self, role: Role) -> Option<&Column> {
        self.columns.iter().find(|column| column.role == role)
    }

    /// What it is to its maker.
    fn meant(&self) -> Meant<'_> {
        let name = |role| match self.column(role).unwrap().name {
            Name::Word(name) => name.to_owned(),
            _ => String::new(),
        };
        Meant {
            directed: self.directed,
            edges: self.edges(),
            names: [Role::Source, Role::Target].map(name),
            says: Box::new(|note| self.says(note)),
            has_way: true,
        }
    }

    /// Whether each type of node, in the order of the call, has the name of the column of the other
    /// end. It is then of the nodes of that column: where one alone has, the call is refused.
    fn of_the_other_end(&self) -> [bool; 2] {
        let named =
            |role, name| !self.is_title && self.column(role).unwrap().name == Name::Word(name);
        self.types.map_or([false; 2], |[first, second]| {
            [named(Role::Target, first), named(Role::Source, second)]
        })
    }

    /// Its edges, those of an undirected one from the smaller name.
    fn edges(&self) -> Vec<Edge> {
        let [sources, targets] =
            [Role::Source, Role::Target].map(|role| self.column(role).unwrap());
        let third = self.column(Role::Third).filter(|_| self.is_asked);
        let types = self
            .types
            .map(|[source, target]| match self.of_the_other_end() {
                [false, false] => [source, target],
                _ => [target, source],
            });
        let edge = |at: usize| {
            let third = third.map(|third| third.cells[at].text());
            let edge = [
                sources.cells[at].text(),
                targets.cells[at].text(),
                third.unwrap_or_default(),
            ];
            typed(edge, types)
        };
        sorted((0..self.rows()).map(edge), self.directed)
    }

    /// Its lines, as [`written`] has them.
    fn written(&self, sep: &str, quote: bool) -> String {
        written(&self.columns, sep, quote)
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

/// The two conditions of a note that says what the first line is, then what the columns have.
fn two_of(note: &str) -> Option<(&str, String)> {
    let of_line = [HEADER, ROWS, FIRST, OVER_AN_EDGE, LAST_OR_TITLE, LAST].into_iter();
    let of_line = of_line.filter(|_| note != OVER_AN_EDGE);
    let mut both = of_line.filter_map(|said| {
        let columns = note.strip_prefix(said)?.strip_prefix(" and ")?;
        Some((said, format!("if {columns}")))
    });
    both.next()
}

/// Whether the note of an option is true of a table of these `columns`, each of which it calls by
/// its name or by its place from 1, and says whether it `has_nodes`, by its place from 0: `if column 3
/// has nodes and columns 1 and 2 have none`, or `if score has no nodes`. `None` for one that is no
/// such condition.
fn holds(note: &str, columns: &[Column], has_nodes: impl Fn(usize) -> bool) -> Option<bool> {
    let words_of = |column: &Column| match column.name {
        Name::Word(name) => name,
        _ => "",
    };
    let note = note.strip_prefix("if ")?;
    let (mut is_true, mut asked) = (None, Vec::new());
    let mut rest = note;
    while !rest.is_empty() {
        // The name of a column may have a blank.
        let is_here = |name: &str| {
            let after = rest.strip_prefix(name).filter(|_| !name.is_empty());
            after.is_some_and(|after| after.starts_with([' ', ',']))
        };
        let named = columns.iter().position(|column| is_here(words_of(column)));
        let word = match named {
            Some(at) => words_of(&columns[at]),
            None => rest.split([' ', ',']).next()?,
        };
        rest = rest[word.len()..].trim_start_matches([' ', ',']);
        match word {
            _ if named.is_some() => asked.extend(named),
            "has" | "have" => {
                let (has, after) = [("nodes", true), ("none", false), ("no nodes", false)]
                    .into_iter()
                    .find_map(|(what, has)| Some((has, rest.strip_prefix(what)?)))?;
                rest = after.trim_start();
                let is = asked.drain(..).all(|at| has_nodes(at) == has);
                is_true = Some(is_true.unwrap_or(true) && is);
            }
            "and" | "column" | "columns" => {}
            place => asked.push(place.parse::<usize>().ok()?.checked_sub(1)?),
        }
    }
    is_true.filter(|_| asked.is_empty())
}

/// The lines of a table of these columns, with `sep` between the cells; each text and each name is
/// in quotes where `quote`.
fn written(columns: &[Column], sep: &str, quote: bool) -> String {
    let in_quotes = |text: &str| match quote {
        true => format!("\"{text}\""),
        false => text.to_owned(),
    };
    let names = columns.iter().filter_map(|column| match &column.name {
        Name::Word(word) => Some(in_quotes(word)),
        Name::Blank => Some(in_quotes("")),
        Name::Unnamed(name) => Some(in_quotes(name)),
        Name::Missing => None,
    });
    let mut lines = names.collect::<Vec<_>>().join(sep) + "\n";
    for at in 0..columns.first().map_or(0, |first| first.cells.len()) {
        let cell = |column: &Column| match &column.cells[at] {
            Cell::Text(text) | Cell::Date(text) => in_quotes(text),
            // A text that is missing; one that is empty needs its quotes between blanks.
            Cell::Empty if quote => "\"\"".to_owned(),
            Cell::Empty if sep == " " => "NA".to_owned(),
            cell => cell.text(),
        };
        let row: Vec<_> = columns.iter().map(cell).collect();
        writeln!(lines, "{}", row.join(sep)).unwrap();
    }
    lines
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
            // Only the first column is passed over for its count: the second is a question.
            table.is_usual = false;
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
/// two of an index ([`of_two_levels`], [`of_to_csv`]): up to three, of which some are ends, are in
/// [`columns_without_a_name_give_the_graph_of_the_table_without_them_or_a_refusal`].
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
    } else if lacks_last && rng.once_in(3) {
        // The nodes of the source count as the numbers of the rows do.
        let rows = table.rows();
        table.columns[0].cells = Values::Counting.cells(rng, rows);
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
        /// The places of the source and of the target.
        ends: [usize; 2],
        /// Their types.
        types: Option<[String; 2]>,
        /// The other table that the note of the read has.
        other: Option<Way>,
    },
    Refused(BuildError),
}

/// Whether the note of an option is true of a table; `None` for one that is no condition.
type Says<'a> = Box<dyn Fn(&str) -> Option<bool> + 'a>;

/// What a table is to its maker.
struct Meant<'a> {
    directed: bool,
    /// Its edges, those of an undirected one from the smaller name.
    edges: Vec<Edge>,
    /// The names of its two ends: an edge, where the first line is guessed to be a row.
    names: [String; 2],
    says: Says<'a>,
    /// Whether one option of a refusal is true of it, where they say conditions.
    has_way: bool,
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
    let types = text.layout().node_types.as_ref();
    let types = types.map(|types| types.names.each_ref().map(String::as_str));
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
        .map(|((source, target), third)| typed([source, target, third], types))
        .collect()
    };
    match text.read(edges) {
        Ok(out) => Outcome::Graph {
            directed: prepared.graph.directed,
            edges: sorted(out.batches.into_iter().flatten(), prepared.graph.directed),
            is_row: text.layout().first_line == FirstLine::Guessed
                && text.layout().header.is_none(),
            ends: [text.layout().source, text.layout().target],
            types: types.map(|types| types.map(str::to_owned)),
            other: prepared
                .reading
                .warning()
                .map(|mut said| said.ways.remove(0)),
        },
        Err(e) => Outcome::Refused(e.into()),
    }
}

/// What a way says of the table, without what it leaves out.
fn claim_of(way: &Way) -> &str {
    way.note
        .split_once("; ")
        .map_or(&*way.note, |(claim, _)| claim)
}

/// What a read gives, or the read by the first option of its refusal whose condition is true as
/// `says` has it, where there is one.
fn read_as_said(asked: &Asked, says: &dyn Fn(&str) -> Option<bool>) -> Outcome {
    let outcome = read(asked);
    let Outcome::Refused(e) = &outcome else {
        return outcome;
    };
    let ways = invalid_input(e, asked, BUDGET).map_or(Vec::new(), |message| message.ways);
    // Which rows are left out is another question than what a column is.
    let mut are_true = (ways.iter())
        .filter(|way| says(claim_of(way)) == Some(true) && !way.command.contains("--skip-invalid"));
    match are_true.find_map(|way| with(asked, &way.command)) {
        Some(next) => read_as_said(&next, says),
        None => outcome,
    }
}

/// What `asked` is with the options `command`; `None` where it is a phrase.
pub(crate) fn with(asked: &Asked, command: &str) -> Option<Asked> {
    let mut asked = asked.clone();
    let words = words(command);
    // `--target=-1` is `--target -1`.
    let two = |word: &'_ String| match word.split_once('=') {
        Some((option, value)) if option.starts_with("--") => vec![option.to_owned(), value.into()],
        _ => vec![word.clone()],
    };
    let words: Vec<_> = words.iter().flat_map(two).collect();
    let mut words = words.iter().map(String::as_str).peekable();
    words.peek().filter(|word| word.starts_with("--"))?;
    while let Some(option) = words.next() {
        let mut value = || words.next().unwrap().to_owned();
        let text = &mut asked.text;
        match option {
            "--source" => text.source = Some(value()),
            "--target" => text.target = Some(value()),
            "--weight" => text.weight = Some(value()),
            "--time" => text.time = Some(value()),
            "--source-type" => text.types.get_or_insert_default()[0] = value(),
            "--target-type" => text.types.get_or_insert_default()[1] = value(),
            "--nodes" => asked.nodes = Some(value().into()),
            "--node-id" => asked.node_id = Some(value()),
            "--node-types" => {
                let types = value();
                let (source, target) = types.split_once(',').unwrap();
                text.node_types = Some([source, target].map(str::to_owned));
            }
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
            "--decimal" => text.decimal = Decimal::named(&value()),
            "--no-comments" => text.comments = false,
            "--skip-invalid" => text.on_invalid = OnInvalid::Skip,
            "--directed" => asked.directed = Some(true),
            "--undirected" => asked.directed = Some(false),
            other => panic!("{other} of {command}"),
        }
    }
    Some(asked)
}

/// Follows every option of every refusal, from the read that is `asked` for, and that of a note whose
/// condition is true. Returns whether that read gives the graph that is `meant`, or what is wrong,
/// after what was `said`.
fn follow(asked: &Asked, meant: &Meant<'_>, said: &str) -> Result<bool, String> {
    match read(asked) {
        Outcome::Graph {
            other: Some(way), ..
        } if (meant.says)(claim_of(&way)) == Some(true) => {
            let next = with(asked, &way.command).expect("the options of another table");
            follow(
                &next,
                meant,
                &format!("{said}{} ({})\n", way.command, way.note),
            )
        }
        Outcome::Graph {
            directed,
            mut edges,
            is_row,
            ..
        } => {
            let mut expected = meant.edges.clone();
            if is_row {
                // Its types are in the order of the columns, whose names nothing says.
                for edges in [&mut edges, &mut expected] {
                    let untyped = edges.drain(..).map(untyped).collect::<Vec<_>>();
                    *edges = sorted(untyped.into_iter(), directed || meant.directed);
                }
                // Words between blanks are taken for a row, and the summary says that it is a guess.
                let [source, target] = meant.names.clone();
                let names = sorted([[source, target, String::new()]].into_iter(), directed);
                if let Some(at) = edges.iter().position(|edge| *edge == names[0]) {
                    edges.remove(at);
                }
            }
            // A graph that nothing says to be directed is the graph of the pairs.
            let found = (
                directed || is_row,
                sorted(edges.into_iter(), meant.directed),
            );
            let show = |directed: bool, edges: &[Edge]| {
                let first: Vec<_> = edges.iter().take(3).map(|edge| edge.join(">")).collect();
                format!(
                    "directed {directed}, {} edges: {}",
                    edges.len(),
                    first.join(" ")
                )
            };
            if found.0 == (meant.directed || is_row) && found.1 == expected {
                Ok(true)
            } else {
                Err(format!(
                    "{said}another graph: {}\n     and not: {}\n",
                    show(found.0, &found.1),
                    show(meant.directed, &expected)
                ))
            }
        }
        Outcome::Refused(e) => {
            let message = invalid_input(&e, asked, BUDGET);
            let message = message.ok_or_else(|| format!("{said}no message: {e:?}\n"))?;
            let ways = message.ways;
            let answers: Vec<_> = ways.iter().map(|way| (meant.says)(claim_of(way))).collect();
            let is_open = answers.iter().any(Option::is_some);
            // A refusal says how many tables it has no option for.
            let has_more = ways.iter().any(|way| way.note.contains(" more table"));
            if meant.has_way && is_open && !has_more && !answers.contains(&Some(true)) {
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
                        meant,
                        &format!("{said}{} ({})\n", way.command, way.note),
                    )?;
                }
            }
            Ok(false)
        }
    }
}

/// A column without a name that has its first value after the rows that the layout is settled from
/// is refused with an option that reads the table, and so do the names that the last way asks for,
/// where the first line has one for each column.
#[test]
fn a_column_without_a_name_that_has_a_late_value_has_a_way_that_reads_the_table() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("headers-late");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("table.csv");
    for (names, row, late, by_names) in [
        ("who,,whom", "a,,b", "x,y,z", true),
        (",who,whom", ",a,b", "x,y,z", true),
        // A mark ends the first rows.
        ("who,whom", "a,b,", "x,y,z", false),
    ] {
        let rows = ABOVE_SAMPLE + 17;
        fs::write(
            &path,
            format!("{names}\n{}{late}\n", format!("{row}\n").repeat(rows)),
        )
        .unwrap();
        let asked = Asked {
            path: path.clone(),
            ..Asked::default()
        };
        let Outcome::Refused(e) = read(&asked) else {
            panic!("{names}: a graph");
        };
        let ways = invalid_input(&e, &asked, BUDGET).unwrap().ways;
        let mut calls = vec![ways[0].command.clone()];
        calls.extend(by_names.then(|| "--source who --target whom".to_owned()));
        for call in calls {
            match read(&with(&asked, &call).unwrap()) {
                Outcome::Graph { edges, .. } => {
                    assert_eq!(edges.len(), rows + 1, "{names}: {call}");
                }
                Outcome::Refused(e) => panic!("{names}: {call}: {e}"),
            }
        }
    }
}

/// The refusal of a column that a table of 30 does not have shows the first 20 names, 40 characters
/// of each, and how many more there are; or it says that what was asked for is two columns. A way
/// asks for a column by its name where that is no longer than the graph takes, 512 bytes, and by
/// its position from there on, and gives the graph in both. It fails when a name is shown whole,
/// when the others are not counted, and when the position is asked for a byte too early or too
/// late.
#[test]
fn a_refusal_of_a_wide_table_shows_the_start_of_the_first_names() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("headers-wide");
    fs::create_dir_all(&dir).unwrap();
    let table = |file: &str, second: usize, first_field: &str| {
        let long = ["x".repeat(513), "y".repeat(second)];
        let short = (2..30).map(|i| format!("n{i}"));
        let names: Vec<String> = long.into_iter().chain(short).collect();
        let row = format!("{first_field},2{}\n", ",7".repeat(28));
        let path = dir.join(file);
        fs::write(&path, format!("{}\n{}", names.join(","), row.repeat(12))).unwrap();
        Asked {
            path,
            ..Asked::default()
        }
    };
    let refused = |asked: &Asked| match read(asked) {
        Outcome::Refused(e) => invalid_input(&e, asked, BUDGET).unwrap(),
        Outcome::Graph { .. } => panic!("a graph"),
    };

    let mut asked = table("asked.csv", 512, "1");
    asked.text.source = Some("nope".to_owned());
    let start = |of: &str| format!("{}…", of.repeat(39));
    let short: Vec<_> = (2..20).map(|i| format!("n{i}")).collect();
    let shown = [start("x"), start("y"), short.join(", ")].join(", ");
    let why = format!("The header has: {shown}, and 10 more.");
    assert_eq!(refused(&asked).why, [why]);
    asked.text.source = Some("n2 + n29".to_owned());
    let headline = refused(&asked).headline;
    assert!(
        headline.contains("n2 + n29 are more than one column"),
        "{headline}"
    );

    // Fractions are seldom nodes: the ways say the ends.
    for (second, named) in [(512, "y".repeat(512)), (513, "2".to_owned())] {
        let asked = table("ends.csv", second, "0.5");
        let ways = refused(&asked).ways.into_iter().map(|way| way.command);
        let calls: Vec<_> = ways.filter(|way| way.starts_with("--source")).collect();
        let call = format!("--source 1 --target {named}");
        assert!(calls.contains(&call), "{second}: {calls:?}");
        for call in &calls {
            let given = read(&with(&asked, call).unwrap());
            assert!(matches!(given, Outcome::Graph { .. }), "{call}");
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
        asked.text.node_types = table.types.map(|types| types.map(str::to_owned));
        let start: String = text
            .lines()
            .take(9)
            .map(|line| format!("{line}\n"))
            .collect();
        let types = table.types;
        let said = format!(
            "{case}, {}, {}, {types:?}:\n{start}",
            SPACE[row], table.form
        );
        let is_usual = table.is_usual && matches!(table.of_the_other_end(), [a, b] if a == b);
        let found = match follow(&asked, &table.meant(), &said) {
            Ok(is_read) if is_read || !is_usual => {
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

/// The values of an end of an edge.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Nodes {
    Words,
    /// Whole numbers, with repeats.
    Whole,
    /// Whole numbers that count from 0 or 1.
    Count,
    /// Whole numbers without a repeat and without order.
    Unordered,
    /// Codes with a point, as those of diseases: `250.01`.
    Codes,
    /// Codes with two points, as those of sections: `1.2.3`.
    Sections,
    Dates,
    /// Dates as a country writes them: `1/2/2026`.
    OtherDates,
    /// Numbers with a fraction, of which small ones have an exponent: `1e-05`.
    Small,
    /// The same without some values, as R writes these: `NA`.
    Missing,
}

impl Nodes {
    /// Those that every row has.
    const ALL: [Self; 9] = [
        Self::Words,
        Self::Whole,
        Self::Count,
        Self::Unordered,
        Self::Codes,
        Self::Sections,
        Self::Dates,
        Self::OtherDates,
        Self::Small,
    ];

    fn cells(self, rng: &mut Rng, rows: usize) -> Vec<Cell> {
        const WORDS: [&str; 7] = ["anna", "bruno", "carla", "dario", "elena", "franco", "gina"];
        let first = rng.below(2);
        let mut unordered: Vec<usize> = (0..rows).map(|at| 3 + 7 * at).collect();
        for at in (1..rows).rev() {
            unordered.swap(at, rng.below(at + 1));
        }
        (0..rows)
            .map(|at| match self {
                Self::Words => Cell::Text(format!("{}{}", rng.one_of(&WORDS), rng.below(3))),
                Self::Whole => Cell::Integer(rng.below(12)),
                Self::Count => Cell::Integer(first + at),
                Self::Unordered => Cell::Integer(unordered[at]),
                Self::Codes => {
                    Cell::Number(format!("{}.{}", 250 + rng.below(9), 1 + rng.below(98)))
                }
                Self::Sections => {
                    Cell::Text(format!("{}.{}.{}", 1 + rng.below(3), rng.below(4), at))
                }
                Self::Dates => Cell::Date(format!("2026-01-{:02}", 1 + rng.below(9))),
                Self::OtherDates => Cell::Date(format!("{}/1/2026", 1 + rng.below(28))),
                Self::Missing if at % 3 == 1 => Cell::Text("NA".to_owned()),
                Self::Small if rng.once_in(2) => Cell::Number(format!("{}e-05", 1 + rng.below(9))),
                Self::Small | Self::Missing => Cell::Number(format!("0.{}5", 1 + rng.below(98))),
            })
            .collect()
    }
}

/// What every value of a column is, but for the empty ones.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Empty,
    Integers,
    /// Numbers with a fraction, or dates.
    Measures,
    Texts,
}

impl Kind {
    fn of(cells: &[Cell]) -> Self {
        let mut kind = Self::Empty;
        for cell in cells {
            kind = match (cell, kind) {
                (Cell::Empty, kind) => kind,
                (Cell::Integer(_), Self::Empty | Self::Integers) => Self::Integers,
                (Cell::Integer(_) | Cell::Number(_) | Cell::Date(_), Self::Texts)
                | (Cell::Text(_), _) => Self::Texts,
                (Cell::Integer(_) | Cell::Number(_) | Cell::Date(_), _) => Self::Measures,
            };
        }
        kind
    }
}

/// A form of the list in which a column without a name is passed over: the only reasons why a
/// column of nodes whose name was taken away is no end of an edge. Both are of the first column.
/// The third form of the list, a column with no value, is of no column of nodes.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Form {
    /// It counts by one from 0 or 1.
    Count,
    /// Its name is empty and in quotes as every name, and each of its values is in quotes, no two
    /// the same.
    Quotes,
}

/// What the first line of a table has no cell for.
#[derive(Clone, Debug, PartialEq)]
enum Short {
    /// Nothing: it has a name or a blank for each column.
    Whole,
    /// The mark that ends each row.
    Marks,
    /// The name that each row starts with, as `write.table()` of R writes these.
    RowNames(Vec<String>),
}

impl Short {
    /// The lines of a table, each row with what the first line has no cell for.
    fn of(&self, lines: &str, sep: &str, quote: bool) -> String {
        let mut text = String::new();
        for (at, line) in lines.lines().enumerate() {
            match (self, at.checked_sub(1)) {
                (Self::Marks, Some(_)) => writeln!(text, "{line}{sep}"),
                (Self::RowNames(names), Some(row)) if quote => {
                    writeln!(text, "\"{}\"{sep}{line}", names[row])
                }
                (Self::RowNames(names), Some(row)) => writeln!(text, "{}{sep}{line}", names[row]),
                _ => writeln!(text, "{line}"),
            }
            .unwrap();
        }
        text
    }
}

/// A table whose columns had a name each, with columns without a name put in, and the names of
/// its ends taken away or not.
#[derive(Clone)]
struct Put {
    columns: Vec<Column>,
    /// The place that each column had before; `None` for one that was put in.
    from: Vec<Option<usize>>,
    quote: bool,
    /// The column that is asked for as the weight, by its name.
    weight: Option<&'static str>,
    /// The types of node that the call gives.
    types: Option<[&'static str; 2]>,
    short: Short,
    /// The columns that have nodes to its maker, where a name does not say it.
    ends: Vec<Name>,
}

impl Put {
    /// The form of the list that the column `at`, which has no name, is passed over in.
    fn form(&self, at: usize) -> Option<Form> {
        let column = &self.columns[at];
        let whole = |cell: &Cell| match cell {
            Cell::Integer(n) => Some(*n),
            _ => None,
        };
        let numbers: Option<Vec<usize>> = column.cells.iter().map(whole).collect();
        let counts = |numbers: &Vec<usize>| {
            numbers[0] < 2 && numbers.windows(2).all(|two| two[1] == two[0] + 1)
        };
        // What [`written`] puts in quotes.
        let in_quotes = |cell: &Cell| matches!(cell, Cell::Text(_) | Cell::Date(_));
        let is_unique =
            (column.cells.iter().enumerate()).all(|(at, cell)| !column.cells[..at].contains(cell));
        // No form is looked for under a first line that is one name short.
        if at > 0 || self.short != Short::Whole {
            None
        } else if numbers.as_ref().is_some_and(counts) {
            Some(Form::Count)
        } else if self.quote
            && column.name == Name::Blank
            && column.cells.iter().all(in_quotes)
            && is_unique
        {
            Some(Form::Quotes)
        } else {
            None
        }
    }

    /// Whether the column `at` has no name and has nodes: an end whose name was taken away, that
    /// is in no form of the list.
    fn has_nodes(&self, at: usize) -> bool {
        let column = self.columns.get(at);
        column.is_some_and(|column| !column.has_name() && column.is_end())
            && self.form(at).is_none()
    }

    /// Whether the note of an option is true of it; `None` for one that is no condition.
    fn says(&self, note: &str) -> Option<bool> {
        // Which mark separates the columns is another question.
        if let Some((_, table)) = note.split_once(" separates its columns and ") {
            return self.says(&format!("if {table}"));
        }
        if let Some((of_line, of_columns)) = two_of(note) {
            return Some(self.says(of_line)? && self.says(&of_columns)?);
        }
        // The names of the rows are the first column of the text.
        let shift = usize::from(matches!(self.short, Short::RowNames(_)));
        let has_nodes = |place: usize| {
            place.checked_sub(shift).is_some_and(|at| {
                let is_end =
                    |column: &Column| column.has_name() && self.ends.contains(&column.name);
                self.has_nodes(at) || self.columns.get(at).is_some_and(is_end)
            })
        };
        Some(match note {
            FIRST => !self.columns[0].has_name() && !self.has_nodes(0),
            HEADER => true,
            ROWS => matches!(self.short, Short::RowNames(_)),
            LAST | LAST_OR_TITLE | OVER_AN_EDGE => self.short == Short::Marks,
            // The first line is no title.
            _ if note.starts_with("if line ") || note.starts_with("its table starts on") => false,
            // What the first line is, is another question than what a column is: where it is
            // taken for a row that is not valid, the option that leaves it out reads a table
            // without names.
            _ if note.starts_with("leave it out") || note.starts_with("leave them out") => false,
            _ => holds(note, &self.columns, has_nodes)?,
        })
    }
}

/// Any table whose columns have a name each: two ends of each kind, by names with and without a
/// direction, and up to three other columns of any values, in any order.
fn of_names(rng: &mut Rng) -> Put {
    const ENDS: [[&str; 2]; 8] = [
        ["who", "whom"],
        ["a", "b"],
        ["name", "friend"],
        ["user", "item"],
        ["Person 1", "Person 2"],
        ["from", "to"],
        ["source", "target"],
        ["payer", "payee"],
    ];
    const OTHERS: [&str; 4] = ["note", "amount", "times", "mark"];
    let rows = match rng.once_in(6) {
        true => ABOVE_SAMPLE + rng.below(20),
        false => 1 + rng.below(8),
    };
    let column = |name, cells| Column {
        role: Role::Aside,
        name: Name::Word(name),
        cells,
    };
    let ends = rng.one_of(&ENDS);
    let mut columns: Vec<Column> = (ends.into_iter())
        .map(|name| column(name, rng.one_of(&Nodes::ALL).cells(rng, rows)))
        .collect();
    let others = rng.below(4);
    for name in &OTHERS[..others] {
        let cells = match rng.once_in(3) {
            true => rng.one_of(&Nodes::ALL).cells(rng, rows),
            false => rng.one_of(&Values::ALL).cells(rng, rows),
        };
        columns.push(column(name, cells));
    }
    if rng.once_in(4) {
        for at in (1..columns.len()).rev() {
            columns.swap(at, rng.below(at + 1));
        }
    }
    let is_weight = |column: &Column| {
        column.name == Name::Word("amount")
            && matches!(Kind::of(&column.cells), Kind::Integers | Kind::Measures)
            && !column
                .cells
                .iter()
                .any(|cell| matches!(cell, Cell::Empty | Cell::Date(_)))
    };
    let weight = columns.iter().any(is_weight) && rng.once_in(2);
    // R numbers the rows from 1, or they have names, no two the same.
    let from_one = rng.once_in(2);
    let row_name = |at: usize| match from_one {
        true => (at + 1).to_string(),
        false => format!("r{at}"),
    };
    let short = match rng.below(4) {
        0 => Short::Marks,
        1 => Short::RowNames((0..rows).map(row_name).collect()),
        _ => Short::Whole,
    };
    Put {
        from: (0..columns.len()).map(Some).collect(),
        columns,
        quote: rng.once_in(3),
        weight: weight.then_some("amount"),
        types: types(rng, ends),
        short,
        // Half of the makers mean the two names, whatever they have, and half mean no column that
        // seldom has nodes.
        ends: match rng.once_in(2) {
            true => ends.map(Name::Word).to_vec(),
            false => Vec::new(),
        },
    }
}

/// Any table whose columns have a name each, with one, two or three columns without a name put
/// in at any places, each under a blank cell or under the name that pandas gives one, with values
/// of any kind. No program is the model: the source of truth is the read of the same table
/// without those columns, by the option of its refusal whose condition is true where it has one.
/// The table gives that graph, or it is refused, and then each option
/// whose condition is true gives it; one is true. It never gives another graph.
///
/// In one table of three whose two ends are the first two columns, one of them or both lose their
/// names, and stay the ends that their maker meant. The table then gives the pairs of that graph,
/// or it is refused: more than three columns may be left, so the pair may be in no option. The
/// only reason to pass such a column over is a [`Form`] of the list, and the graph is then that
/// of the table without it. Nothing that a column holds is another reason: codes with a point,
/// dates, numbers with a fraction and whole numbers in any order are nodes without a name as they
/// are under one.
///
/// One table of four has a mark at the end of each row, and one has the name of each row before
/// it, as `write.table()` of R writes them: the first line is then one name short. The source of
/// truth is the same, with the same marks or names of rows. No form of the list is looked for
/// there: a column without a name that is an end by an answer makes a refusal.
///
/// Left out, each for its reason:
/// - Names of rows before a last column that has no value in the rows that are looked at: a mark
///   that ends each row has the same bytes there.
/// - Blanks between the columns: a blank cell is no field there, and `Unnamed: 0` is two.
/// - The name of an end is taken away only in a table of 20 rows at most: a form is seen in the
///   first 100 rows, and may not hold after them.
/// - The name of an end that is not one of the first two columns: `x,y,from,` has the ends `x`
///   and `y`, as it has where each column has a name.
#[test]
fn columns_without_a_name_give_the_graph_of_the_table_without_them_or_a_refusal() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("headers-put");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("table.csv");
    let mut rng = Rng(SplitMix64::new(0x0984_0002));
    // The tables that are wrong, by their form: how many, and the first.
    let mut wrong: BTreeMap<String, (usize, String)> = BTreeMap::new();
    // By what the first line has no cell for: the tables that are refused, and those that are read.
    let (mut read_of, mut graphs, mut forms_met) = ([[0; 2]; 3], 0, BTreeMap::new());
    for case in 0..12_000 {
        let mut table = of_names(&mut rng);
        let sep = rng.one_of(&[",", ",", ";", "\t", "|"]);
        let mut asked = Asked {
            path: path.clone(),
            ..Asked::default()
        };
        asked.text.weight = table.weight.map(str::to_owned);
        asked.text.node_types = table.types.map(|types| types.map(str::to_owned));
        let lines = |columns: &[Column], short: &Short| {
            short.of(&written(columns, sep, table.quote), sep, table.quote)
        };
        let outcome = |columns: &[Column], short: &Short| {
            fs::write(&path, lines(columns, short)).unwrap();
            read(&asked)
        };
        let named = table.columns.clone();
        let rows = named[0].cells.len();
        let mut forms = vec![match table.short {
            Short::Whole => "a whole first line".to_owned(),
            Short::Marks => "a mark at the end of each row".to_owned(),
            Short::RowNames(_) => "names of rows".to_owned(),
        }];
        // Where the names have the types in another order than the columns are, the table without
        // them has other nodes.
        if let Outcome::Graph {
            mut ends, types, ..
        } = outcome(&named, &Short::Whole)
            && (types.is_none() || ends == [0, 1] && types == asked.text.node_types)
            && rows <= 20
            && rng.once_in(3)
        {
            ends.sort_unstable();
            let lose = rng.one_of(&[[true, false], [false, true], [true, true]]);
            for at in (0..2).filter(|&at| ends == [0, 1] && lose[at]) {
                let column = &mut table.columns[at];
                // It has nodes under its name too.
                table.ends.push(column.name.clone());
                (column.role, column.name) = (Role::Source, blank(&mut rng, at));
                forms.push(format!(
                    "an end of {:?} under {}",
                    Kind::of(&column.cells),
                    column.name.form()
                ));
            }
        }
        for _ in 0..=rng.below(3) {
            let at = rng.below(table.columns.len() + 1);
            let name = blank(&mut rng, at);
            let values = rng.one_of(&Values::ALL);
            let nodes = rng.one_of(&Nodes::ALL);
            let (form, cells) = match rng.once_in(3) {
                true => (format!("{nodes:?}"), nodes.cells(&mut rng, rows)),
                false => (format!("{values:?}"), values.cells(&mut rng, rows)),
            };
            forms.push(format!("{form} under {}", name.form()));
            let role = Role::Aside;
            table.columns.insert(at, Column { role, name, cells });
            table.from.insert(at, None);
        }
        // pandas calls a blank cell by its place.
        for (at, column) in table.columns.iter_mut().enumerate() {
            if let Name::Unnamed(name) = &mut column.name {
                *name = format!("Unnamed: {at}");
            }
        }
        // A first line of marks alone is no line of names: which line the header is, is another
        // question.
        if table
            .columns
            .iter()
            .all(|column| column.name == Name::Blank)
        {
            continue;
        }
        let ends = |column: &(usize, &Column)| !column.1.has_name() && column.1.is_end();
        let ends: Vec<usize> = (table.columns.iter().enumerate())
            .filter(ends)
            .map(|(at, _)| at)
            .collect();
        let by_form: Vec<usize> = (ends.iter().copied())
            .filter(|&at| table.form(at).is_some())
            .collect();
        for &at in &by_form {
            *forms_met
                .entry(format!("{:?}", table.form(at)))
                .or_insert(0) += 1;
        }
        // The table without its columns that have no nodes.
        let without: Vec<Column> = (named.iter().enumerate())
            .filter(|(at, _)| by_form.iter().all(|&end| table.from[end] != Some(*at)))
            .map(|(_, column)| column.clone())
            .collect();
        let has_no_value =
            |column: &Column| (column.cells.iter().take(100)).all(|cell| *cell == Cell::Empty);
        let ends_empty = |columns: &[Column]| columns.last().is_some_and(has_no_value);
        if matches!(table.short, Short::RowNames(_))
            && (ends_empty(&table.columns) || ends_empty(&without))
        {
            continue;
        }
        let text = lines(&table.columns, &table.short);
        let start: String = text
            .lines()
            .take(9)
            .map(|line| format!("{line}\n"))
            .collect();
        forms.sort();
        let form = forms.join(", ");
        let said = format!("{case}, {form}, {:?}:\n{start}", table.types);
        let is_meant = ends.len() > by_form.len();
        fs::write(&path, lines(&without, &table.short)).unwrap();
        let bare = Put {
            columns: without.clone(),
            ..table.clone()
        };
        let found = match read_as_said(&asked, &|note| bare.says(note)) {
            // What the first line is, is another question than what a column is.
            Outcome::Graph { is_row: true, .. } => continue,
            // The types then have the name of the end that is passed over, as the refusal of a crossed
            // type says it.
            Outcome::Graph { types, .. }
                if !by_form.is_empty() && types != asked.text.node_types =>
            {
                continue;
            }
            Outcome::Graph {
                directed,
                edges,
                ends,
                ..
            } => {
                graphs += 1;
                let shift = usize::from(matches!(table.short, Short::RowNames(_)));
                table.ends = ends
                    .map(|at| without[at.checked_sub(shift).expect(&said)].name.clone())
                    .to_vec();
                // The name of one end alone says no direction.
                let directed = directed && !is_meant;
                let meant = Meant {
                    directed,
                    edges: sorted(edges.into_iter(), directed),
                    names: [String::new(), String::new()],
                    says: Box::new(|note| table.says(note)),
                    has_way: !is_meant,
                };
                fs::write(&path, &text).unwrap();
                let short = match table.short {
                    Short::Whole => 0,
                    Short::Marks => 1,
                    Short::RowNames(_) => 2,
                };
                follow(&asked, &meant, &said)
                    .map(|is_read| read_of[short][usize::from(is_read)] += 1)
            }
            // Fewer than two columns are left without them: a table of two columns has no other
            // ends than these, and the rule reads it.
            Outcome::Refused(_) if without.len() < 2 + usize::from(table.weight.is_some()) => {
                continue;
            }
            // A type has the name of the other end of that table, where an end of that name is passed
            // over by a sign.
            Outcome::Refused(BuildError::Text(TextError::CrossedType(_))) => continue,
            // No graph without them, and none with them. Where a mark ends each row, their values may
            // say that the first column is no name of a row: the graph is then that of the names.
            Outcome::Refused(_) => {
                let named = match outcome(&without, &Short::Whole) {
                    Outcome::Graph {
                        directed, edges, ..
                    } if matches!(table.short, Short::Marks) => {
                        Some(sorted(edges.into_iter(), directed))
                    }
                    _ => None,
                };
                fs::write(&path, &text).unwrap();
                match read(&asked) {
                    Outcome::Graph {
                        directed, edges, ..
                    } if named != Some(sorted(edges.iter().cloned(), directed)) => Err(format!(
                        "{said}a graph of {} edges, and the table without them is refused\n",
                        edges.len()
                    )),
                    _ => Ok(()),
                }
            }
        };
        if let Err(found) = found {
            wrong.entry(form).or_insert((0, found)).0 += 1;
        }
    }
    let mut report = String::new();
    for (form, (tables, first)) in &wrong {
        writeln!(report, "{form}: {tables} tables. The first: {first}").unwrap();
    }
    assert!(report.is_empty(), "{report}");
    // Most tables are a graph without those columns, many are read and many are refused under
    // each kind of first line, and each form of a column of nodes is met.
    let of_each = read_of.iter().flatten().min();
    assert!(
        graphs > 8_500 && of_each > Some(&150),
        "{graphs} {read_of:?}"
    );
    assert_eq!(forms_met.len(), 2, "{forms_met:?}");
}

/// Any table of two ends that no name says, among other columns: numbers with a fraction, dates, and
/// columns with a name that seldom is of nodes, at any place; and others after the ends. With a header or
/// without one, each type of node given or not, the first column asked for as the weight or not.
/// The source of truth is the ends of the maker. The table is read where they are the first two
/// columns that are left, and else refused; of the options one is true, and it gives the graph.
#[test]
fn an_end_that_only_its_place_says_is_none_of_a_number_or_a_date_in_silence() {
    const ENDS: [[&str; 2]; 4] = [
        ["who", "whom"],
        ["a", "b"],
        ["user", "item"],
        ["node1", "node2"],
    ];
    const NODES: [Nodes; 4] = [Nodes::Words, Nodes::Whole, Nodes::Count, Nodes::Unordered];
    const NO_NODES: [(&str, Nodes); 11] = [
        ("score", Nodes::Codes),
        ("when", Nodes::Dates),
        ("sim", Nodes::Small),
        ("day", Nodes::OtherDates),
        ("stars", Nodes::Missing),
        ("ID", Nodes::Count),
        ("time", Nodes::Unordered),
        ("Date", Nodes::Words),
        ("weight", Nodes::Whole),
        ("rating", Nodes::Whole),
        ("index", Nodes::Count),
    ];
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("headers-doubt");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("table.csv");
    let mut rng = Rng(SplitMix64::new(0x0984_0004));
    let mut read_of = [0; 2];
    for case in 0..4_000 {
        let rows = 1 + rng.below(12);
        let has_header = !rng.once_in(3);
        let names = rng.one_of(&ENDS);
        let column = |rng: &mut Rng, role, name, nodes: Nodes| Column {
            role,
            name: Name::Word(name),
            cells: nodes.cells(rng, rows),
        };
        let mut columns: Vec<Column> = [Role::Source, Role::Target]
            .into_iter()
            .zip(names)
            .map(|(role, name)| {
                let nodes = rng.one_of(&NODES);
                column(&mut rng, role, name, nodes)
            })
            .collect();
        // An edge from a node to itself is another subject.
        let [mut sources, mut targets] = [0, 1].map(|at| columns[at].cells.clone());
        let is_loop: Vec<bool> = (sources.iter().zip(&targets))
            .map(|(a, b)| a == b)
            .collect();
        for cells in [&mut sources, &mut targets] {
            let mut is_loop = is_loop.iter();
            cells.retain(|_| !is_loop.next().unwrap());
        }
        if sources.is_empty() {
            continue;
        }
        let rows = sources.len();
        (columns[0].cells, columns[1].cells) = (sources, targets);
        if rng.once_in(2) {
            let cells = rng.one_of(&NODES).cells(&mut rng, rows);
            columns.push(Column {
                role: Role::Aside,
                name: Name::Word("note"),
                cells,
            });
        }
        // Without a header only what a column has says it.
        let all = if has_header {
            &NO_NODES[..]
        } else {
            &NO_NODES[..5]
        };
        let from = rng.below(all.len());
        for &(name, nodes) in all.iter().cycle().skip(from).take(1 + rng.below(2)) {
            let at = rng.below(columns.len() + 1);
            let cells = nodes.cells(&mut rng, rows);
            columns.insert(
                at,
                Column {
                    role: Role::Aside,
                    name: Name::Word(name),
                    cells,
                },
            );
        }
        let sep = rng.one_of(&[",", ";", "\t", "|"]);
        let text = written(&columns, sep, rng.once_in(3));
        let text = match has_header {
            true => &*text,
            false => text.split_once('\n').unwrap().1,
        };
        fs::write(&path, text).unwrap();
        let types = rng.once_in(3).then_some(["reader", "book"]);
        let mut asked = Asked {
            path: path.clone(),
            ..Asked::default()
        };
        asked.text.node_types = types.map(|types| types.map(str::to_owned));
        asked.text.header = if has_header {
            Header::Present
        } else {
            Header::Absent
        };
        let weight = columns
            .iter()
            .position(|column| column.name == Name::Word("score"));
        let weight = weight.filter(|_| rng.once_in(3));
        asked.text.weight = weight.map(|at| (at + 1).to_string());
        let ends = [Role::Source, Role::Target]
            .map(|role| columns.iter().find(|column| column.role == role).unwrap());
        let third = |at: usize| {
            let weight = weight.map(|column| columns[column].cells[at].text());
            weight.map_or(String::new(), |weight| {
                weight.parse::<f64>().unwrap().to_string()
            })
        };
        let edge = |at: usize| {
            let [source, target] = ends.map(|end| end.cells[at].text());
            typed([source, target, third(at)], types)
        };
        let meant = Meant {
            directed: false,
            edges: sorted((0..rows).map(edge), false),
            names: names.map(str::to_owned),
            says: Box::new(|note| holds(note, &columns, |at| columns[at].is_end())),
            has_way: true,
        };
        let start: String = text
            .lines()
            .take(9)
            .map(|line| format!("{line}\n"))
            .collect();
        let said = format!("{case}, {types:?}, weight {weight:?}:\n{start}");
        let left: Vec<_> = (columns.iter().enumerate())
            .filter(|(at, _)| Some(*at) != weight)
            .collect();
        let is_usual = left[..2].iter().all(|(_, column)| column.is_end());
        let is_read = follow(&asked, &meant, &said).unwrap_or_else(|found| panic!("{found}"));
        assert_eq!(is_read, is_usual, "{said}");
        read_of[usize::from(is_read)] += 1;
    }
    assert!(read_of.iter().all(|&tables| tables > 1_000), "{read_of:?}");
}
