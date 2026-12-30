// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What the column of a table is that its first line leaves without a name, and what an end of the
//! edges is that only its place says ([`of_doubtful`]).
//!
//! Programs write the names of the columns, and leave out that of the first when it names the rows;
//! a mark may end each row and not the names; a person leaves a cell of the header blank, or writes
//! a title. The same bytes may be of two of these, which are then two graphs. So such a column is
//! never made an end of the edges, nor passed over, by a guess. [`of_short`] has the answers of a
//! first line with one name fewer than each row has fields: the table is read where a sign leaves
//! one answer, and else it is refused with an option for each. [`of_whole`] has those of a header
//! that has a name or a blank for each column: a column without a name is passed over only in the
//! forms of a closed list, which [`Head::names_rows`] and [`Column::has_no_value`] are, and every
//! other table that has one before an end is refused with an option for each pair. The list is in
//! `docs/spec/graph-semantics.md` § 2.3.
//!
//! That the two ends of an edge are alike, both of integers or both of text, is a sign of a short
//! first line only, and only where it is asked ([`Head::two_types`]). Where it is not, it says
//! nothing, for an answer or against one.

use super::detect::Line;
use super::header::{is_none, is_type_of};
use super::names::ColumnNames;
use super::number::Numbers;
use super::parse::{decimal_id, each_field, float, is_blank, signed, unsigned};
use super::time::{Written, written};
use super::time_format::TimeFormat;

/// What the column without a name is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Nameless {
    /// The first: it names the rows, by their numbers or by words, and is no end of an edge.
    Rows,
    /// The last: a mark ends each row, or its name is missing.
    Last,
    /// The last, or none, since the first line is a title and no header: the graph is the same.
    LastOrTitle,
    /// Of the columns whose cell of the header is blank, those `with` nodes are ends of an edge,
    /// and those `without` are none: all that are before the last end and have a value. An answer
    /// that is not the only one has a column in one of the two, so that it is the table where what
    /// it says of them is true.
    Ends {
        /// The ends of an edge that have no name.
        with: Vec<usize>,
        /// The columns that are passed over.
        without: Vec<usize>,
    },
}

/// How a first column without a name names the rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowNames {
    /// By whole numbers that count by one from 0 or 1.
    Numbers,
    /// By words, or by other numbers.
    Words,
}

/// A table by one of the answers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reading {
    /// The answer.
    pub nameless: Nameless,
    /// Position of the source column.
    pub source: usize,
    /// Position of the target column.
    pub target: usize,
    /// Position of the weight column.
    pub weight: Option<usize>,
    /// Position of the time column.
    pub time: Option<usize>,
    /// What the names of the ends, or a comment, say of the direction.
    pub directed: Option<bool>,
    /// The types of node of the source and of the target, where the caller or the header gives two.
    pub node_types: Option<[String; 2]>,
    /// Positions of the columns that give the type of each of the two.
    pub types: Option<[usize; 2]>,
}

impl Reading {
    /// Whether each column has the role that it has in `other`: the graphs then differ at most in
    /// what the names say of the direction.
    pub(super) fn has_the_columns_of(&self, other: &Self) -> bool {
        let columns = |of: &Self| (of.source, of.target, of.weight, of.time, of.types);
        columns(self) == columns(other)
    }

    /// The places that the options and the condition of this answer say.
    pub(super) fn said(&self) -> Vec<usize> {
        let mut said = vec![self.source, self.target];
        if let Nameless::Ends { with, without } = &self.nameless {
            said.extend(with.iter().chain(without));
        }
        said
    }
}

/// A column of a table that is one of its first two, and that no name and no option calls an end:
/// what it has, or its name, is seldom that of a node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Doubt {
    /// Its name, or its place where it has none.
    pub column: String,
    /// Why it may be none.
    pub sign: NoEnd,
    /// The table by each answer to whether it has the nodes.
    pub readings: Vec<Reading>,
    /// The names of the columns that the answers say.
    pub names: ColumnNames,
}

/// The sign that a column is no end of the edges.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NoEnd {
    /// Its name, such as `id`, `rating` or `date`.
    Name,
    /// Its values are numbers with a fraction, dates, or marks alone: the first of them.
    Value(String),
    /// Each row has this arrow in it, which may be between the two nodes of an edge.
    Between {
        /// The arrow.
        arrow: String,
        /// The marks that make a table with the two nodes in their columns when they take the place
        /// of the arrow, each with these columns: that of the fields, and a blank where the arrow is
        /// in a word. Empty where the arrow is a column between two others, or where more than two
        /// names are around it.
        instead: Vec<(u8, [usize; 2])>,
        /// Whether that table is directed; `None` where neither the arrow nor a comment says it.
        directed: Option<bool>,
        /// Whether the first line of the text has it too, and so names no column.
        is_in_first_line: bool,
    },
    /// No identifier has its type in Parquet, which is this one.
    Type(String),
}

/// What every value of a column is, but for the empty ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// There is none.
    Empty,
    Integers,
    Texts,
}

/// A column of the first rows.
#[derive(Clone, Copy)]
pub(super) struct Column {
    kind: Kind,
    /// Whether its values are 0, 1, 2, or 1, 2, 3, without a gap.
    counts: bool,
    /// Whether no two are the same, and none is empty.
    is_unique: bool,
    /// Whether each is between quotes.
    is_quoted: bool,
}

/// An arrow that every row has.
pub(super) struct Arrow {
    /// Its column in the first row.
    pub(super) at: usize,
    pub(super) text: String,
    /// Whether it is the whole column in each row, between two others.
    pub(super) is_alone: bool,
    /// Whether it points from the first of its nodes to the second in each row.
    pub(super) is_to_second: bool,
    /// [`NoEnd::Between`].
    pub(super) instead: Vec<(u8, [usize; 2])>,
}

impl Column {
    fn of(mut values: Vec<&[u8]>, is_quoted: bool) -> Self {
        let number = |value: &[u8]| std::str::from_utf8(value).ok()?.parse::<u64>().ok();
        let first = values.first().and_then(|value| number(value));
        let counts = first.is_some_and(|first| {
            first < 2
                && (first..)
                    .zip(&values)
                    .all(|(is, value)| number(value) == Some(is))
        });
        let kind = Kind::of(&values);
        values.sort_unstable();
        Self {
            kind,
            counts,
            is_unique: values.first().is_some_and(|first| !first.is_empty())
                && values.windows(2).all(|two| two[0] != two[1]),
            is_quoted,
        }
    }

    /// Whether no first row has a value in it.
    pub(super) fn has_no_value(self) -> bool {
        self.kind == Kind::Empty
    }

    /// How it names the rows, where it does.
    pub(super) fn row_names(self) -> RowNames {
        if self.counts {
            RowNames::Numbers
        } else {
            RowNames::Words
        }
    }
}

/// Whether `value` is text without a letter and without a digit: `->`, `--`, `:`.
pub(super) fn is_mark(value: &[u8]) -> bool {
    let text = str::from_utf8(value);
    text.is_ok_and(|text| !text.is_empty() && !text.contains(char::is_alphanumeric))
}

/// Whether `value` is a mark with a head: `->`, `<=>`, `>`.
fn is_arrow(value: &[u8]) -> bool {
    const HEADS: [char; 5] = ['<', '>', '\u{2190}', '\u{2192}', '\u{2194}'];
    is_mark(value) && str::from_utf8(value).is_ok_and(|mark| mark.contains(HEADS))
}

/// What `text` has before and after `arrow`; `None` where that is not both.
fn sides_of<'t>(text: &'t str, arrow: &str) -> Option<[&'t str; 2]> {
    let (before, after) = text.split_once(arrow)?;
    let is_end = |c: char| c.is_whitespace() || "<-=".contains(c);
    let sides = [before, after].map(|side| side.trim_matches(is_end));
    (!sides.contains(&"")).then_some(sides)
}

/// The arrow that `text` has in it, with a head to the right and a shaft.
fn arrow_in(text: &[u8]) -> Option<&'static str> {
    let has = |arrow: &&str| {
        text.windows(arrow.len())
            .any(|part| part == arrow.as_bytes())
    };
    ["->", "=>", "\u{2192}"].into_iter().find(has)
}

/// The first line of a text and its first rows.
#[derive(Clone, Copy)]
pub(super) struct Head<'a> {
    pub(super) line: &'a [u8],
    pub(super) rows: &'a [Line<'a>],
    pub(super) delimiter: Option<u8>,
    /// Whether the text has two types of node, one at each end of an edge: that two ends are alike,
    /// or are not, is then no sign.
    pub(super) two_types: bool,
}

impl<'a> Head<'a> {
    /// The columns that `place` gives one of `places` to, each from its values in the first rows.
    fn gather(self, places: usize, place: impl Fn(usize) -> Option<usize>) -> Vec<Column> {
        let mut values = vec![Vec::with_capacity(self.rows.len()); places];
        let mut are_quoted = vec![true; places];
        for Line { text: row, .. } in self.rows {
            let mut at = 0;
            let _ = each_field(row, self.delimiter, |field| {
                if let Some(place) = place(at) {
                    values[place].push(field.value(row));
                    are_quoted[place] &= field.is_cell(row);
                }
                at += 1;
            });
        }
        let columns = values.into_iter().zip(are_quoted);
        columns
            .map(|(values, is_quoted)| Column::of(values, is_quoted))
            .collect()
    }

    /// The first `columns` columns.
    pub(super) fn columns(self, columns: usize) -> Vec<Column> {
        self.gather(columns, |at| Some(at).filter(|&at| at < columns))
    }

    /// The value of the field `at` of `row`, if it has one.
    fn value(self, row: &'a [u8], at: usize) -> Option<&'a [u8]> {
        let (mut found, mut place) = (None, 0);
        let _ = each_field(row, self.delimiter, |field| {
            if place == at {
                found = Some(field.value(row));
            }
            place += 1;
        });
        found
    }

    /// The arrow that every row has, between two of its columns or in its text between two names.
    pub(super) fn arrow(self) -> Option<Arrow> {
        let first = self.rows.first()?.text;
        let (mut alone, mut within, mut columns) = (None, None, 0);
        let _ = each_field(first, self.delimiter, |field| {
            let value = field.value(first);
            if columns > 0 && alone.is_none() && is_arrow(value) {
                alone = str::from_utf8(value).ok().map(|arrow| (columns, arrow));
            }
            if within.is_none() {
                within = arrow_in(value).map(|arrow| (columns, arrow));
            }
            columns += 1;
        });
        let rows = || self.rows.iter().map(|row| row.text);
        let is_column = |at, arrow: &str| {
            at + 1 < columns && rows().all(|row| self.value(row, at) == Some(arrow.as_bytes()))
        };
        let alone = alone.filter(|&(at, arrow)| is_column(at, arrow));
        let (at, arrow) = alone.or(within)?;
        // Nothing tells a name of two words from two columns between blanks.
        let around = |text| sides_of(str::from_utf8(text).ok()?, arrow);
        let in_field = |row| around(self.value(row, at)?);
        let sides = rows().map(|row| match self.delimiter {
            None => around(row),
            Some(_) => in_field(row),
        });
        let sides: Option<Vec<[&str; 2]>> = sides.collect();
        if alone.is_none() && sides.is_none() {
            return None;
        }
        let sides = sides.unwrap_or_default().concat();
        // `10:30 anna` and `1 5` are more than a name.
        let is_name = |side: &&str| {
            let mut words = side.split_whitespace();
            words.clone().count() == 1 || words.all(|word| word.contains(char::is_alphabetic))
        };
        let is_one = sides.iter().all(|side| arrow_in(side.as_bytes()).is_none());
        let are_names = !sides.is_empty() && is_one && sides.iter().all(is_name);
        let has_blank = sides.iter().any(|side| side.contains(char::is_whitespace));
        // The fields before that of the arrow stay; a comma between blanks makes two of the line.
        let here = [at, at + 1];
        let mark = (are_names && (has_blank || alone.is_none()))
            .then(|| self.delimiter.map_or((b',', [0, 1]), |mark| (mark, here)));
        let is_in_words = alone.is_none() && is_one && rows().all(|row| in_field(row).is_some());
        let blank = (self.delimiter.is_none() && is_in_words).then_some((b' ', here));
        // `a<->b` has a head on both sides.
        let is_back = |row| {
            let has = |head| str::from_utf8(row).is_ok_and(|row| row.contains(head));
            ["<-", "<=", "\u{2190}"].into_iter().any(has)
        };
        let is_there = |mark: &&str| str::from_utf8(first).is_ok_and(|row| row.contains(mark));
        let whole = ["<->", "<=>"].into_iter().find(is_there);
        Some(Arrow {
            at,
            text: whole.unwrap_or(arrow).to_owned(),
            is_alone: alone.is_some(),
            is_to_second: arrow.ends_with(['>', '\u{2192}'])
                && match alone {
                    Some(_) => !arrow.starts_with(['<', '\u{2190}']),
                    None => !rows().any(is_back),
                },
            instead: mark.into_iter().chain(blank).collect(),
        })
    }

    /// The first value of a column that is seldom a node.
    ///
    /// It says how much or when: a number that is no whole one, an amount of money, or a date, as the
    /// readers of the weights and of the times take them. One is enough, whatever the others are, but
    /// for a number of letters and digits alone, which may be a name: the hash `12e4567`. It counts
    /// where every value says how much or when. What stands for no value is neither.
    ///
    /// Or it is a mark, and so is every value: none has a letter or a digit, as the `->` of
    /// `0 -> 1`.
    pub(super) fn no_node(self, at: usize) -> Option<&'a [u8]> {
        let values = self.rows.iter().filter_map(|row| self.value(row.text, at));
        let mut values: Vec<_> = values.filter(|value| !value.is_empty()).collect();
        if values.iter().all(|value| is_mark(value)) {
            return values.first().copied();
        }
        values.retain(|value| !is_none(value));
        let is_date = |value: &[u8]| {
            written(value) == Some(Written::Date) || !TimeFormat::that_read(&[value]).is_empty()
        };
        let is_number = |value: &[u8]| {
            float(value).is_ok() || Numbers::is_one(value) || Numbers::is_amount(value)
        };
        let may_be_a_name = |value: &[u8]| {
            let has = |of: fn(&u8) -> bool| value.iter().any(of);
            value.iter().all(u8::is_ascii_alphanumeric)
                && has(u8::is_ascii_alphabetic)
                && has(u8::is_ascii_digit)
                && !is_date(value)
        };
        let is_measure =
            |value: &&&[u8]| !is_integer(value) && (is_number(value) || is_date(value));
        let are_all = || values.iter().all(|v| is_integer(v) || is_measure(&v));
        let first = (values.iter())
            .find(|value| is_measure(value) && !may_be_a_name(value))
            .or_else(|| values.iter().find(is_measure).filter(|_| are_all()));
        first.copied()
    }

    pub(super) fn column(self, at: usize) -> Column {
        self.gather(1, |found| (found == at).then_some(0))[0]
    }

    /// Whether every field of the first line is between quotes.
    fn has_quoted_names(self) -> bool {
        let mut is_quoted = true;
        let read = each_field(self.line, self.delimiter, |field| {
            is_quoted &= field.is_cell(self.line);
        });
        read.is_ok() && is_quoted
    }

    /// Whether the columns are aligned at their ends, as `to_string()` of pandas and `print()` of R
    /// write them: every line is as long as the first, which has blanks where the rows have their
    /// names.
    fn is_aligned(self) -> bool {
        let letters = |line: &[u8]| line.iter().filter(|&&b| b & 0xC0 != 0x80).count();
        let all = letters(self.line);
        self.delimiter.is_none()
            && self.line.first().is_some_and(|&b| is_blank(b))
            && self.rows.iter().all(|row| letters(row.text) == all)
    }

    /// Whether each row ends with a mark that no value is after, not even `""`.
    pub(super) fn ends_with_marks(self) -> bool {
        let is_mark = |&Line { text: row, .. }: &Line<'_>| {
            let mut last = false;
            let read = each_field(row, self.delimiter, |field| {
                last = field.value(row).is_empty() && !field.is_cell(row);
            });
            read.is_ok() && last
        };
        self.delimiter.is_some() && self.rows.iter().all(is_mark)
    }

    /// What two columns are as the ends of an edge.
    fn ends(self, [source, target]: [usize; 2]) -> Ends {
        let kinds = [source, target].map(|at| self.column(at).kind);
        let are_of_no_nodes = [source, target]
            .iter()
            .any(|&at| self.no_node(at).is_some());
        let are_empty = kinds.contains(&Kind::Empty);
        let are_alike = kinds[0] == kinds[1] && !are_empty && !are_of_no_nodes;
        Ends {
            are_alike: (!self.two_types).then_some(are_alike),
            are_of_no_nodes,
            are_empty,
        }
    }

    /// Whether `column`, the first of a header, which leaves it without a name, names the rows,
    /// and is no end of an edge: one that pandas gave a name where it `is_called`, else one of an
    /// empty name. It does in two forms, which are the defaults of the programs:
    ///
    /// - its whole numbers count by one from 0 or 1, as `to_csv()` of pandas writes its index;
    /// - R wrote it: its name is empty and in quotes, as every name, each of its values is in
    ///   quotes, and no two are the same.
    pub(super) fn names_rows(self, column: Column, is_called: bool) -> bool {
        column.counts
            || !is_called && column.is_quoted && column.is_unique && self.has_quoted_names()
    }
}

/// Two columns, as the ends of an edge.
#[derive(Clone, Copy)]
struct Ends {
    /// Whether both have integers, or both have texts, that may be nodes; `None` where that is not
    /// asked.
    are_alike: Option<bool>,
    /// Whether one of them is [of no node](Head::no_node).
    are_of_no_nodes: bool,
    /// Whether one of them has no value.
    are_empty: bool,
}

/// Whether a value is a whole number, also as a program wrote it with a fraction of zeros.
fn is_integer(value: &[u8]) -> bool {
    decimal_id(value).is_some() || signed(value, true).is_ok() || unsigned(value, true).is_ok()
}

impl Kind {
    fn of(values: &[&[u8]]) -> Self {
        let mut values = values.iter().filter(|value| !value.is_empty());
        match values.next() {
            None => Self::Empty,
            Some(first) if is_integer(first) && values.all(|value| is_integer(value)) => {
                Self::Integers
            }
            Some(_) => Self::Texts,
        }
    }
}

/// The tables that a header with a name or a blank for each column may be, each with what it
/// counts on, and whether the first of them is the only one, to be read. `nameless` are the columns
/// without a name that the caller asked for nothing. Of them, those `empty` have no value, and
/// `rows` is the first column where it [names the rows](Head::names_rows): no other is passed
/// over. `passing` gives the table whose ends are none of some columns, and fails where fewer than
/// two columns are left; `ends` gives its two ends.
///
/// The ends are the first two columns that are left when those two forms are passed over. Where
/// neither is without a name, or no other column is left, the table is read. Else it may be each of
/// these, the ones with more names first: the pairs of the first three columns that are left, but
/// a pair that passes over a column with a name, and the first two columns that have a name. No
/// column that has a name is ever passed over. Where the column that names the rows leaves fewer
/// than two others, it may be an end, and nothing says that it is: the table is not read.
pub(crate) fn of_whole<T, E>(
    nameless: &[usize],
    [empty, rows]: [&[usize]; 2],
    passing: impl Fn(&[usize]) -> Result<T, E>,
    ends: impl Fn(&T) -> [usize; 2],
) -> Result<(Vec<(Nameless, T)>, bool), E> {
    let listed = [empty, rows].concat();
    let (first, passed, are_named) = match passing(&listed) {
        Ok(first) => (first, listed, true),
        Err(_) => (passing(empty)?, empty.to_vec(), false),
    };
    let with = |table: &T| -> Vec<usize> {
        let ends = ends(table).into_iter();
        ends.filter(|at| nameless.contains(at)).collect()
    };
    let without_one = |at: &usize| passing(&[&passed[..], &[*at]].concat()).ok();
    let others: Vec<T> = (with(&first).iter().filter_map(without_one))
        .chain(passing(nameless).ok())
        .collect();
    let mut tables = vec![first];
    for table in others {
        if tables.iter().all(|found| ends(found) != ends(&table)) {
            tables.push(table);
        }
    }
    let is_read = tables.len() == 1 && (are_named || with(&tables[0]).is_empty());
    tables.sort_by_key(|table| with(table).len());
    // What a table counts on: its ends that have no name, and the columns without a name before
    // its last end that it passes over, also the one that names the rows. One without a value is
    // none of them: a later value in it is not valid.
    let answer = |table: T| {
        let ends = ends(&table);
        let last = ends[0].max(ends[1]);
        let is_left = |at: &usize| *at < last && !ends.contains(at) && !empty.contains(at);
        let without: Vec<usize> = nameless.iter().copied().filter(is_left).collect();
        let nameless = match (&with(&table)[..], &without[..]) {
            ([], [0]) => Nameless::Rows,
            (with, _) => Nameless::Ends {
                with: with.to_vec(),
                without,
            },
        };
        (nameless, table)
    };
    Ok((tables.into_iter().map(answer).collect(), is_read))
}

/// The tables that a text may be where some columns may be ends of an edge or not, whether they
/// have a name or none: one for each answer to all of the `questions`, those of the most columns
/// without nodes first. Each says every one of them that it counts on, so that the graph of the
/// option whose condition is true is the right one. There is none where these are more than two:
/// a condition of so many parts is not read, and one option alone would seem to be the answer. The
/// columns `empty` have no value, and `passing` and `ends` are those of [`of_whole`].
pub(crate) fn of_questions<T, E>(
    questions: &[usize],
    empty: &[usize],
    passing: impl Fn(&[usize]) -> Result<T, E>,
    ends: impl Fn(&T) -> [usize; 2],
) -> Vec<(Nameless, T)> {
    let last = |table: &T| ends(table).into_iter().max();
    let without = |nodes: &[usize]| -> Vec<usize> {
        let mut passed = questions.to_vec();
        passed.retain(|at| !nodes.contains(at));
        passed
    };
    let of = |nodes: &[usize]| passing(&[empty, &without(nodes)].concat()).ok();
    // The first two columns without a question: those after them are none of an edge.
    let most = of(&[]).as_ref().and_then(last).unwrap_or(usize::MAX);
    let mut asked = questions.to_vec();
    asked.retain(|&at| at < most);
    let answers: &[&[usize]] = match asked[..] {
        [] => &[&[]],
        [one] => &[&[], &[one]],
        [one, two] => &[&[], &[one], &[two], &[one, two]],
        _ => &[],
    };
    let mut tables: Vec<(Nameless, T)> = Vec::new();
    for nodes in answers {
        let Some(table) = of(nodes) else {
            continue;
        };
        if tables.iter().any(|(_, found)| ends(found) == ends(&table)) {
            continue;
        }
        let mut without = without(nodes);
        without.retain(|&at| Some(at) < last(&table));
        let mut with = nodes.to_vec();
        with.retain(|at| ends(&table).contains(at));
        tables.push((Nameless::Ends { with, without }, table));
    }
    tables
}

/// The names, in lower case, of the columns that seldom have nodes: they number the rows, or say when
/// or how much. The list is that of `docs/spec/graph-semantics.md` § 2.3, which
/// `docs/tools/check_graph_semantics.py` compares with this one.
const OF_NO_NODES: [&str; 14] = [
    "id",
    "index",
    "weight",
    "score",
    "rating",
    "amount",
    "price",
    "quantity",
    "count",
    "time",
    "timestamp",
    "date",
    "datetime",
    "year",
];

/// Whether the column `at` of those with these names seldom has nodes, by its name alone or as the
/// type of the nodes beside it, `user_type` of `user`.
pub(crate) fn is_of_no_nodes<'n>(name: impl Fn(usize) -> Option<&'n str>, at: usize) -> bool {
    let Some(own) = name(at).map(str::trim) else {
        return false;
    };
    let beside = [at.checked_sub(1), Some(at + 1)].into_iter().flatten();
    OF_NO_NODES.iter().any(|no| own.eq_ignore_ascii_case(no))
        || (beside.filter_map(name)).any(|nodes| is_type_of(own, nodes.trim()))
}

/// The table `read`, whose ends its columns have by their places alone, or the tables that it may
/// be. The columns `doubtful` are those that seldom have nodes, and `passed` those passed over
/// before. An end among the doubtful may be none: the table is then that of the first two columns
/// that are left without them. Where fewer than two are left, `read` is the only answer, and it is
/// read where it `is_only`: the table has no other column. `passing` and `ends` are those of
/// [`of_whole`].
///
/// The answer whose ends are both of columns that may have nodes is before the other, but where both
/// ends of `read` are doubtful: these are alike, as codes with a point at both ends are.
pub(crate) fn of_doubtful<T, E>(
    read: T,
    [doubtful, passed]: [&[usize]; 2],
    is_only: bool,
    passing: impl Fn(&[usize]) -> Result<T, E>,
    ends: impl Fn(&T) -> [usize; 2],
) -> Result<T, Vec<(Nameless, T)>> {
    let doubted = ends(&read)
        .iter()
        .filter(|at| doubtful.contains(at))
        .count();
    if doubted == 0 {
        return Ok(read);
    }
    let other = passing(&[passed, doubtful].concat()).ok();
    if other.is_none() && is_only {
        return Ok(read);
    }
    let answer = |table: T| {
        let ends = ends(&table);
        let is_before = |at: &&usize| **at < ends[0].max(ends[1]);
        let (with, without) = (doubtful.iter().filter(is_before).copied())
            .chain(ends.into_iter().filter(|at| doubtful.contains(at)))
            .partition::<Vec<usize>, _>(|at| ends.contains(at));
        let sorted = |mut columns: Vec<usize>| {
            columns.sort_unstable();
            columns.dedup();
            columns
        };
        (
            Nameless::Ends {
                with: sorted(with),
                without: sorted(without),
            },
            table,
        )
    };
    let mut tables: Vec<T> = other.into_iter().chain([read]).collect();
    if doubted == 2 {
        tables.reverse();
    }
    Err(tables.into_iter().map(answer).collect())
}

/// The answers that may be true of a first line with one name fewer than each row has fields, the
/// first of them the most common, and whether the table is read by it. `ends` are the two ends when
/// the first column has no name, and when the last has none or the line is a title; `None` where the
/// columns asked for are not there. `is_header` where its words, or the caller, say that it is no
/// title. The table is read where one answer alone is true, unless it is the last column and this
/// has values: a weight would be left out with nothing said. And it is read where the rows count and
/// their name, or that of the last column, is missing, but nothing tells which: R writes numbered
/// rows so (`write.table(quote=FALSE)`), and a last name is seldom missing. The caller then says
/// both.
///
/// - `Rows`: the first fields may name the rows. They count from 0 or 1, no two are the same, or a
///   program wrote the names: each is in quotes, and so is each first field, or the columns are
///   aligned. Where that program did not write the names of the rows too, no end is then
///   [of no node](Head::no_node), and none is without a value either, but where they count.
/// - `Last`: a mark ends each row, or its name is missing: it is not so that a program wrote the
///   names of the rows too. It did where the first fields count, or the two ends after them are
///   alike; and, for names in quotes, no two first fields are the same, as R has them.
/// - `LastOrTitle`: beside that, no program wrote the names, no word is a name, and no mark ends each
///   row. Where the rows count, and the ends after their numbers are alike, those of a title are too:
///   `who whom` over `1 anna bruno` is no title.
pub(super) fn of_short(
    head: Head<'_>,
    is_header: bool,
    [after, before]: [Option<[usize; 2]>; 2],
) -> (Vec<Nameless>, bool) {
    let first = head.column(0);
    let is_marked = head.ends_with_marks();
    let is_quoted = head.has_quoted_names() && first.is_quoted;
    let is_aligned = head.is_aligned();
    let of_program = is_quoted || is_aligned;
    let counts = first.counts && head.rows.len() > 1;
    let after = after.map(|ends| head.ends(ends));
    let [alike_after, alike_before] =
        [after, before.map(|ends| head.ends(ends))].map(|ends| ends?.are_alike);
    let numbers_edges = counts && alike_after == Some(true);
    // Row numbers that start again, as those of two tables that were put together.
    let are_repeated =
        first.kind == Kind::Integers && alike_after == Some(true) && alike_before != Some(true);
    // `"from","to"` over `"anna","bruno",5` may lack the name of a weight. So may names in quotes
    // over first fields that repeat: R has no two rows of one name.
    let names_rows =
        (is_aligned || is_quoted && first.is_unique) && (counts || alike_after == Some(true));
    let rows = after.is_some_and(|ends| {
        names_rows
            || (counts || first.is_unique || of_program || are_repeated)
                && !ends.are_of_no_nodes
                && (counts || !ends.are_empty)
    });
    let last = before.is_some() && (is_marked || !names_rows);
    let title =
        !of_program && !is_marked && !is_header && !(numbers_edges && alike_before == Some(false));
    let of_last = last.then_some(match title {
        true => Nameless::LastOrTitle,
        false => Nameless::Last,
    });
    let left: Vec<_> = (rows.then_some(Nameless::Rows).into_iter())
        .chain(of_last)
        .collect();
    let is_read = match left[..] {
        [Nameless::Rows] => true,
        [Nameless::Last] => is_marked,
        [Nameless::Rows, Nameless::Last] => numbers_edges && !is_marked,
        _ => false,
    };
    (left, is_read)
}
