// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The tables that the rows of a text may be, once its mark and its first line are known.
//!
//! Programs write the names of the columns, and leave out that of the first when it names the rows;
//! a mark may end each row and not the names; a person leaves a cell of the header blank, or writes
//! a title. The same bytes may be of two of these, which are then two graphs. So the names are laid
//! over the columns in each way that they may lie ([`Lie`]), the columns in question of each give
//! their [`answers`], and a sign of the text leaves an answer out or none does.

use std::cell::OnceCell;

use everygraph_format::columns::MAX_NAME_BYTES;

use super::arrow::Arrow;
use super::ends::{Answer, Has, Passed, answers, is_of_no_nodes};
use super::excerpt;
use super::grid::{Body, COLUMNS, Row};
use super::reading::NoEnd;
use super::roles::Roles;
use super::value::{Column, Values};
use crate::text::options::has_no_name;
use crate::text::{TextError, TextOptions};

/// How the names of the first line lie over the columns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Lie {
    /// Each over its own, or there are none.
    Each,
    /// The first column has none, and names the rows.
    AfterFirst,
    /// The last column has none, or the line is a title.
    BeforeLast,
}

/// The rows of a text, and what its first line says of them.
#[derive(Debug)]
pub(super) struct Table<'t, 'a> {
    pub(super) options: &'t TextOptions,
    /// The first line, where it is above the rows.
    pub(super) first: Option<Row<'t, 'a>>,
    pub(super) names: Option<Vec<String>>,
    pub(super) body: Body<'t, 'a>,
    /// The fields that each row has.
    pub(super) columns: usize,
    /// Whether the first line has one name fewer.
    pub(super) is_short: bool,
    /// Whether its words, or the caller, say that the first line is a header and no title.
    pub(super) is_header: bool,
    /// Whether the text has two types of node, one at each end of an edge: that two ends are alike,
    /// or are not, is then no sign.
    pub(super) two_types: bool,
    /// [`Text::has_late_value`](super::Text).
    pub(super) has_late_value: bool,
    /// What the first [`COLUMNS`] columns are, once it is asked.
    facts: Vec<OnceCell<Column<'a>>>,
}

/// One table that the text may be.
#[derive(Clone, Debug)]
pub(super) struct Candidate {
    pub(super) lie: Lie,
    pub(super) answer: Answer<Roles>,
    /// Whether it is the same table wherever the name lacks.
    pub(super) is_either: bool,
    /// Whether the first line may be a title.
    pub(super) may_be_title: bool,
}

impl Candidate {
    pub(super) fn ends(&self) -> [usize; 2] {
        self.answer.table.ends
    }

    fn is_same_as(&self, other: &Self) -> bool {
        self.answer.table.is_same_as(&other.answer.table)
    }

    /// Whether each column in question has a name.
    fn has_names(&self, table: &Table<'_, '_>) -> bool {
        let mut asked = self.answer.with.iter().chain(&self.answer.without);
        asked.all(|&at| !table.name(self.lie, at).is_some_and(has_no_name))
    }

    /// Whether its columns have the roles that they have in `other`.
    pub(super) fn has_columns_of(&self, other: &Self) -> bool {
        self.answer.table.columns() == other.answer.table.columns()
    }

    /// Makes one of this and `other`, the same table where the first column has no name and this one
    /// where the last has none: what is true of the columns in both is said of them. The names are
    /// those of `other` where the first column `names_rows`.
    fn join(&mut self, other: &Self, names_rows: bool) {
        self.is_either = true;
        if names_rows {
            self.lie = other.lie;
        }
        let theirs = &other.answer;
        let first = (!theirs.table.is_used(0)).then_some(0);
        self.answer.with.extend(&theirs.with);
        self.answer
            .without
            .extend(theirs.without.iter().copied().chain(first));
        for columns in [&mut self.answer.with, &mut self.answer.without] {
            columns.sort_unstable();
            columns.dedup();
        }
    }
}

/// The tables that a text may be, the first of them the one that is read, where it is.
#[derive(Debug)]
pub(super) struct Candidates {
    pub(super) all: Vec<Candidate>,
    /// The first question that they leave open; `None` where the text is read.
    pub(super) question: Option<Asks>,
    /// [`Answers::is_only`](super::ends::Answers).
    pub(super) is_only: bool,
}

/// The tables of one [`Lie`], and what they leave open.
#[derive(Debug, Default)]
struct OfLie {
    all: Vec<Candidate>,
    question: Option<Asks>,
    is_only: bool,
}

/// What a table leaves open.
#[derive(Clone, Debug)]
pub(super) enum Asks {
    /// Which column the first line leaves without a name.
    Short,
    /// Whether this column has nodes.
    End(usize, NoEnd),
    /// The same of so many columns that there is no answer for each.
    TooMany(usize),
    /// Whether the edge is between the two sides of an arrow.
    Arrow(Arrow),
}

impl<'t, 'a> Table<'t, 'a> {
    pub(super) fn new(
        options: &'t TextOptions,
        (first, names): (Option<Row<'t, 'a>>, Option<Vec<String>>),
        body: Body<'t, 'a>,
        (columns, is_short): (usize, bool),
    ) -> Self {
        Self {
            options,
            first,
            names,
            body,
            columns,
            is_short,
            is_header: false,
            two_types: false,
            has_late_value: false,
            facts: vec![OnceCell::new(); columns.min(COLUMNS)],
        }
    }

    pub(super) fn column(&self, at: usize) -> Column<'a> {
        match self.facts.get(at) {
            Some(facts) => *facts.get_or_init(|| self.body.column(at)),
            None => self.body.column(at),
        }
    }

    /// The name of the column `at`; empty where it has none, and `None` in a text without names.
    pub(super) fn name(&self, lie: Lie, at: usize) -> Option<&str> {
        let names = self.names.as_deref()?;
        let at = match lie {
            Lie::AfterFirst => at.checked_sub(1),
            _ => Some(at),
        };
        Some(at.and_then(|at| names.get(at)).map_or("", String::as_str))
    }

    /// What a refusal calls the column `at`.
    pub(super) fn called(&self, lie: Lie, at: usize) -> String {
        match self.name(lie, at) {
            Some(name) if !name.trim().is_empty() && name.len() <= MAX_NAME_BYTES => {
                name.to_owned()
            }
            _ => format!("column {}", at + 1),
        }
    }

    /// The roles of the columns, no end being one that is `passed` over.
    ///
    /// # Errors
    ///
    /// Those of [`Roles::of`].
    pub(super) fn roles(&self, lie: Lie, passed: &[usize]) -> Result<Roles, TextError> {
        let blank = |of: Lie| (lie == of).then_some("").into_iter();
        let names = self.names.as_deref().map(|names| {
            blank(Lie::AfterFirst)
                .chain(names.iter().map(String::as_str))
                .chain(blank(Lie::BeforeLast))
        });
        Roles::of(self.options, names, self.columns, passed)
    }

    /// What the column `at` has, where the caller asks for the `roles`.
    fn has(&self, lie: Lie, roles: &Roles, at: usize) -> Has {
        if roles.asks_for(at) {
            return Has::ARole;
        }
        if self.name(lie, at).is_some_and(has_no_name) {
            return Has::Question(NoEnd::Blank);
        }
        if is_of_no_nodes(|at| self.name(lie, at).filter(|_| at < self.columns), at) {
            return Has::Question(NoEnd::Name);
        }
        match self.column(at).no_node {
            Some(value) => Has::Question(NoEnd::Value(excerpt(value))),
            None => Has::Nodes,
        }
    }

    /// The columns that a form of the list passes over, where the names lie so.
    fn passed(&self, lie: Lie, roles: &Roles) -> Passed {
        let is_blank =
            |at: usize| self.name(lie, at).is_some_and(has_no_name) && !roles.asks_for(at);
        let looked_at = || (0..self.columns.min(COLUMNS)).filter(|&at| is_blank(at));
        let has_no_value = |at: &usize| !self.has_late_value && self.column(*at).is_empty();
        let mut empty: Vec<usize> = looked_at().filter(has_no_value).collect();
        let rows = match lie {
            Lie::AfterFirst => true,
            Lie::Each => is_blank(0) && !empty.contains(&0) && self.names_rows(),
            Lie::BeforeLast => false,
        };
        empty.retain(|&at| at > 0 || !rows);
        if lie == Lie::BeforeLast && !empty.contains(&(self.columns - 1)) {
            empty.push(self.columns - 1);
        }
        Passed { empty, rows }
    }

    /// Whether the first column, which a header leaves without a name, names the rows, and is no
    /// end of an edge. It does in two forms, which are the defaults of the programs:
    ///
    /// - its whole numbers count by one from 0 or 1, as `to_csv()` of pandas writes its index;
    /// - R wrote it: its name is empty and in quotes, as every name, each of its values is in
    ///   quotes, and no two are the same.
    fn names_rows(&self) -> bool {
        let column = self.column(0);
        let is_called = !self
            .name(Lie::Each, 0)
            .is_some_and(|name| name.trim().is_empty());
        let is_of_r = || {
            let is_quoted = self.first.is_some_and(|first| first.is_quoted());
            !is_called && column.is_quoted && column.is_unique && is_quoted
        };
        column.counts || is_of_r()
    }

    /// The tables where the names lie so, and what they leave open.
    ///
    /// # Errors
    ///
    /// Those of [`Self::roles`], and that of one column asked for as both ends.
    fn of_lie(&self, lie: Lie) -> Result<OfLie, TextError> {
        let all = self.roles(lie, &[])?;
        let passed = self.passed(lie, &all);
        // The names or the caller say the ends, whatever the columns have.
        let has = |at: usize| match all.are_said() {
            true => Has::Nodes,
            false => self.has(lie, &all, at),
        };
        let found = answers(
            self.columns,
            has,
            passed,
            |passed| self.roles(lie, passed),
            |roles| roles.ends,
        )?;
        let question = match (found.too_many, found.question) {
            (Some(columns), _) => Some(Asks::TooMany(columns)),
            (None, question) => question.map(|(at, sign)| Asks::End(at, sign)),
        };
        let same = found
            .tables
            .iter()
            .map(|answer| answer.table.ends)
            .find(|[a, b]| a == b);
        if let Some([at, _]) = same {
            return Err(TextError::SameColumn(self.called(lie, at)));
        }
        let candidates = found.tables.into_iter();
        let candidates = candidates.map(|answer| Candidate {
            lie,
            answer,
            is_either: false,
            may_be_title: false,
        });
        Ok(OfLie {
            all: candidates.collect(),
            question,
            is_only: found.is_only,
        })
    }

    /// The tables that the text may be.
    ///
    /// # Errors
    ///
    /// The refusal of the columns that are asked for, where they are in none.
    pub(super) fn candidates(&self) -> Result<Candidates, TextError> {
        if !self.is_short {
            let OfLie {
                all,
                question,
                is_only,
            } = self.of_lie(Lie::Each)?;
            return Ok(Candidates {
                all,
                question,
                is_only,
            });
        }
        match [self.of_lie(Lie::AfterFirst), self.of_lie(Lie::BeforeLast)] {
            [Err(e), Err(_)] => Err(e),
            [after, before] => {
                Ok(self.of_short(after.unwrap_or_default(), before.unwrap_or_default()))
            }
        }
    }

    /// The tables of a first line with one name fewer than each row has fields: those where the
    /// first column has no name (`after`), and those where the last has none or the line is a title
    /// (`before`). A sign leaves some of them out. The text is read where one is left, unless it
    /// is the last column that lacks a name and this has values: a weight would be left out with
    /// nothing said. And it is read where the rows count and their name, or that of the last
    /// column, is missing, but nothing tells which: R writes numbered rows so
    /// (`write.table(quote=FALSE)`), and a last name is seldom missing. The other table is then
    /// the second, and the read says both.
    fn of_short(
        &self,
        OfLie {
            all: mut after,
            question: asks_after,
            is_only: after_only,
        }: OfLie,
        OfLie {
            all: mut before,
            question: asks_before,
            is_only: before_only,
        }: OfLie,
    ) -> Candidates {
        let signs = ShortSigns::of(self, &after, &before);
        after.retain(|table| signs.may_name_rows(self, table.ends()));
        if signs.names_all && asks_after.is_some() && !signs.names_rows {
            after.clear();
        }
        if !signs.may_lack_last {
            before.clear();
        }
        for table in &mut before {
            table.may_be_title = signs.may_be_title;
        }
        after.retain(|table| {
            let same = before.iter_mut().find(|other| other.is_same_as(table));
            same.map(|same| same.join(table, signs.names_rows || signs.counts))
                .is_none()
        });
        let is_one =
            |tables: &[Candidate], asks: &Option<Asks>| tables.len() == 1 && asks.is_none();
        let is_read = match (is_one(&after, &asks_after), is_one(&before, &asks_before)) {
            (true, _) if before.is_empty() => true,
            (_, true) if after.is_empty() => signs.is_marked || before[0].is_either,
            (true, true) => signs.numbers_edges && !signs.is_marked && !signs.may_be_title,
            _ => false,
        };
        let is_doubt = after.is_empty() || before.is_empty();
        let is_only = match before.is_empty() {
            true => after_only,
            false => before_only,
        };
        let asks = if before.is_empty() {
            asks_after
        } else {
            asks_before
        };
        let question = match asks {
            _ if is_read => None,
            Some(asks) if is_doubt => Some(asks),
            _ => Some(Asks::Short),
        };
        // The same table wherever the name lacks is the first.
        let (mut all, before): (Vec<_>, Vec<_>) =
            before.into_iter().partition(|table| table.is_either);
        all.extend(in_turn(after, before));
        Candidates {
            all,
            question,
            is_only,
        }
    }

    /// Whether the two `ends` are alike: both have integers, or both have text, that may be nodes.
    /// `None` where that is not asked.
    fn are_alike(&self, ends: [usize; 2]) -> Option<bool> {
        let [source, target] = ends.map(|at| self.column(at));
        let have_nodes = source.no_node.is_none() && target.no_node.is_none();
        let are_alike = source.values == target.values && !source.is_empty() && have_nodes;
        (!self.two_types).then_some(are_alike)
    }
}

/// The signs of a first line with one name fewer than each row has fields.
///
/// - The first column names the rows where its fields count from 0 or 1, no two are the same, or a
///   program wrote the names: each is in quotes, and so is each first field, or the columns are
///   aligned. Where that program did not write the names of the rows too, no end is then of no
///   node, and none is without a value either.
/// - The first column does not name the rows where a mark ends each row and not the line, no
///   program wrote the names of the rows, and one of the two columns after it may have no nodes,
///   and has a name.
/// - The last column has no name where a mark ends each row, or its name is missing: it is not so
///   that a program wrote the names of the rows too. It did where the first fields count, or the
///   two ends after them are alike; and, for names in quotes, no two first fields are the same, as
///   R has them.
/// - The line is a title where, beside that, no program wrote the names, no word is a name, and no
///   mark ends each row. Where the rows count, and the ends after their numbers are alike, those
///   of a title are too: `who whom` over `1 anna bruno` is no title.
#[derive(Clone, Copy, Debug)]
struct ShortSigns {
    /// Whether a mark ends each row.
    is_marked: bool,
    /// Whether one does, and none ends the first line; and no column that is in question after the
    /// first has a blank name.
    names_all: bool,
    /// Whether the first fields count over two rows or more.
    counts: bool,
    /// Whether a program wrote the names of the rows.
    names_rows: bool,
    /// Whether the first fields may be names of rows by themselves.
    may_be_names: bool,
    /// Whether the rows count, and the two ends after their numbers are alike.
    numbers_edges: bool,
    may_lack_last: bool,
    may_be_title: bool,
}

impl ShortSigns {
    fn of(table: &Table<'_, '_>, after: &[Candidate], before: &[Candidate]) -> Self {
        let first = table.column(0);
        let is_marked = !table.has_late_value && table.body.ends_with_marks();
        // The first line has a name for each column but the one after the last mark.
        let is_whole = table.first.is_some_and(|line| !line.ends_with_mark())
            && after.iter().all(|found| found.has_names(table));
        let is_line_quoted = table.first.is_some_and(|line| line.is_quoted());
        let is_quoted = is_line_quoted && first.is_quoted;
        let line = table.first.map_or(&b""[..], |line| line.record.text);
        let is_aligned = table.body.is_aligned(line);
        let of_program = is_quoted || is_aligned;
        let counts = first.counts && table.body.rows().nth(1).is_some();
        let alike = |tables: &[Candidate]| -> Vec<Option<bool>> {
            tables
                .iter()
                .map(|found| table.are_alike(found.ends()))
                .collect()
        };
        let (alike_after, alike_before) = (alike(after), alike(before));
        let is_alike_after = alike_after.contains(&Some(true));
        let is_alike_before = alike_before.contains(&Some(true));
        // Row numbers that start again, as those of two tables that were put together.
        let are_repeated = first.values == Values::Integers && is_alike_after && !is_alike_before;
        // `"from","to"` over `"anna","bruno",5` may lack the name of a weight. So may names in
        // quotes over first fields that repeat: R has no two rows of one name.
        let names_rows = (is_aligned || is_quoted && first.is_unique) && (counts || is_alike_after);
        let numbers_edges = counts && is_alike_after;
        let is_unlike_before = !is_alike_before && alike_before.contains(&Some(false));
        Self {
            is_marked,
            names_all: is_marked && is_whole,
            counts,
            names_rows,
            may_be_names: counts || first.is_unique || of_program || are_repeated,
            numbers_edges,
            may_lack_last: is_marked || !names_rows,
            may_be_title: !of_program
                && !is_marked
                && !table.is_header
                && !(numbers_edges && is_unlike_before),
        }
    }

    /// Whether the first column may name the rows of a table with these `ends`.
    fn may_name_rows(self, table: &Table<'_, '_>, ends: [usize; 2]) -> bool {
        let columns = ends.map(|at| table.column(at));
        let has_nodes = columns.iter().all(|column| column.no_node.is_none());
        let has_values = columns.iter().all(|column| !column.is_empty());
        self.names_rows || self.may_be_names && has_nodes && has_values
    }
}

/// The tables of `one` and of `other` in turn, so that a refusal which does not show all has the first
/// of each.
fn in_turn(one: Vec<Candidate>, other: Vec<Candidate>) -> Vec<Candidate> {
    let mut all = Vec::with_capacity(one.len() + other.len());
    let (mut one, mut other) = (one.into_iter(), other.into_iter());
    loop {
        let two = [one.next(), other.next()];
        if two.iter().all(Option::is_none) {
            return all;
        }
        all.extend(two.into_iter().flatten());
    }
}
