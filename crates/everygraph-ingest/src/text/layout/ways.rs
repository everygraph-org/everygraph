// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What a text is by its table: read, or refused with the call of each table that it may be.
//!
//! A call is tried on the bytes that are there ([`pinned`]). It says what the text does not say by
//! itself, and no more: so what an option promises is what the next read gives.

use super::arrow::{Arrow, mark_after};
use super::edits::edits_of;
use super::first::may_name;
use super::others::{by_one_of, tables_of};
use super::reading::{Call, Claim, NoEnd, Open, Question, Reading, SHOWN, Top};
use super::roles::Roles;
use super::settled::{First, settle};
use super::table::{Asks, Candidate, Candidates, Lie, Table};
use super::tried::{Expected, has_rows, pinned};
use super::{Held, Tell, Text, Verdict, may_be_table};
use crate::text::header::of_nodes;
use crate::text::options::has_no_name;
use crate::text::{ColumnNames, Delimiter, TextError};

/// What a text is, whose `table` may be one of several.
pub(super) fn of_table(
    text: &Text<'_>,
    table: Table<'_, '_>,
    first: First,
    tell: Tell,
    held: &mut Held<'_>,
) -> Result<Verdict, TextError> {
    let found = match table.candidates() {
        Ok(found) => found,
        // `0->1` has one column.
        Err(e) => {
            let open = match arrow_alone(text, &table, tell, held)? {
                Some(arrow) => open(text, table, first, Vec::new(), Asks::Arrow(arrow), held)?,
                None => return Err(e),
            };
            return match open {
                Verdict::Open(Some(open)) if open.has_no_table() => Err(e),
                open => Ok(open),
            };
        }
    };
    check_nodes(&table)?;
    let arrow = arrow_between(&table, &found).map(Asks::Arrow);
    let Candidates {
        mut all,
        question,
        is_only,
    } = found;
    // Another direction of the same columns is no other table where the names or the caller say one.
    if question.is_none() {
        let (first, others) = all.split_at(1);
        let is_other = (others.first()).is_some_and(|other| !other.has_columns_of(&first[0]));
        all.truncate(1 + usize::from(is_other));
    }
    // Among the tables of other questions, one that the read would only say is one more.
    let has_other = all.len() > 1;
    let is_one_of = (has_other && tell == Tell::Tables).then_some(Asks::Short);
    if let Some(question) = arrow.or(question).or(is_one_of) {
        return match tell {
            Tell::Nothing => Ok(Verdict::Open(None)),
            _ => open(text, table, first, all, question, held),
        };
    }
    let other = match all.get(1).filter(|_| tell == Tell::All) {
        None => None,
        Some(other) => Wanted::of(&table, other).reading(text, &table, held)?,
    };
    let options = table.options;
    let mut settled = settle(text, table, first, all.swap_remove(0))?;
    if is_only {
        // No other column has its nodes, but this one may be no table of edges.
        let is_there = |rows| has_rows(rows) || !text.complete && may_be_table(rows);
        settled.check_that(is_there, text, options, held)?;
    }
    settled.layout.other = other.map(Box::new);
    settled.has_other = has_other;
    Ok(Verdict::Read(Box::new(settled)))
}

/// Refuses a table of nodes.
fn check_nodes(table: &Table<'_, '_>) -> Result<(), TextError> {
    let is_asked = table.options.source.is_some() || table.options.target.is_some();
    let names = table.names.iter().flatten().map(String::as_str);
    match of_nodes(names).filter(|_| !is_asked) {
        Some(column) => Err(TextError::OfNodes(column.to_owned())),
        None => Ok(()),
    }
}

/// The arrow between the two nodes of each edge in a text of one column, `0->1`, where the caller asks
/// for no end and no mark that is looked for only here separates the columns: `a:->:b`.
fn arrow_alone(
    text: &Text<'_>,
    table: &Table<'_, '_>,
    tell: Tell,
    held: &mut Held<'_>,
) -> Result<Option<Arrow>, TextError> {
    let is_asked = table.options.source.is_some() || table.options.target.is_some();
    if table.columns != 1 || is_asked || tell == Tell::Nothing {
        return Ok(None);
    }
    let arrow = Arrow::of(table.body);
    let may_have_mark = arrow.is_some() && text.head.delimiter == Delimiter::Auto;
    let has_mark = may_have_mark && by_one_of(b":^~", text, table.options, held)?.is_some();
    Ok(arrow.filter(|_| !has_mark))
}

/// The arrow that may be between the two nodes of each edge, where neither the names nor the caller
/// say the ends.
///
/// After the first two columns an arrow that compares says nothing: `TP53 d1 < 0.05`. Nor does one
/// in the text of a column that is no end. A mark that names have too, `Home > Kitchen`, counts in a
/// cell only where the other end has no nodes.
fn arrow_between(table: &Table<'_, '_>, found: &Candidates) -> Option<Arrow> {
    let roles = &found.all.first()?.answer.table;
    if roles.are_said() || roles.asked != [None; 2] {
        return None;
    }
    let arrow = Arrow::of(table.body)?;
    let has_nodes = |at: usize| table.column(at).no_node.is_none();
    let ends_with = |at: usize| {
        found
            .all
            .iter()
            .map(Candidate::ends)
            .find(|ends| ends.contains(&at))
    };
    let of_end = ends_with(arrow.at);
    let is_there = match arrow.beside() {
        Some(beside) => {
            of_end.is_some() || beside.into_iter().all(has_nodes) && !arrow.compares(table.body)
        }
        None if arrow.may_be_in_names => {
            of_end.is_some_and(|ends| ends.into_iter().any(|at| at != arrow.at && !has_nodes(at)))
        }
        None => of_end.is_some() || table.body.grid.mark.is_none(),
    };
    is_there.then_some(arrow)
}

/// The tables that the text may be by the candidates `all`, and what the question `asks`.
///
/// # Errors
///
/// [`TextError::NotATable`] where its rows are of none of them.
fn open(
    text: &Text<'_>,
    table: Table<'_, '_>,
    first: First,
    mut all: Vec<Candidate>,
    asks: Asks,
    held: &mut Held<'_>,
) -> Result<Verdict, TextError> {
    let before = held.bytes();
    let mut wanted: Vec<Wanted> = all.iter().map(|found| Wanted::of(&table, found)).collect();
    let mut edits = Vec::new();
    if let Asks::Arrow(arrow) = &asks {
        edits = edits_of(text, &table, arrow, held)?;
        beside(&table, &all, arrow, &mut wanted);
    }
    let lie = all.first().map_or(Lie::Each, |first| first.lie);
    let names = named_by(&table, &wanted);
    let count = wanted.len();
    let (mut readings, mut tried) = (Vec::new(), 0);
    for one in &wanted {
        if readings.len() == SHOWN {
            break;
        }
        readings.extend(one.reading_by(text, &table, &names, held)?);
        tried += 1;
    }
    let mut more = count - tried;
    let is_short = matches!(asks, Asks::Short) && all.iter().any(|one| one.may_be_title);
    if is_short && let Some(line) = names_below(&table) {
        // The last column has no name, or this line names them all.
        let line = text.line(line);
        for reading in &mut readings {
            if reading.counts_on.first() == Some(&Claim::TitleOrNoName) {
                reading.counts_on.push(Claim::IsEdge(line));
            }
        }
        let call = Call {
            skip_lines: Some(line - 1),
            header: Some(true),
            ..Call::default()
        };
        let found = tables_of(text, table.options, &call, &|_| Claim::IsHeader(line), held)?;
        let named = found.map(|found| found.tables).unwrap_or_default();
        more += named.more;
        readings.extend(named.readings);
        more += readings.len().saturating_sub(SHOWN);
        readings.truncate(SHOWN);
    }
    held.back_to(before)?;
    let top = table.body.grid.row(0).map_or(0, |row| row.record.line);
    let question = match asks {
        Asks::Short => Question::Short {
            names: table.columns - 1,
        },
        Asks::End(_, NoEnd::Blank) => Question::NoName,
        Asks::End(at, sign) => Question::End {
            column: table.called(lie, at),
            sign,
        },
        Asks::TooMany(columns) => Question::TooMany(columns),
        Asks::Arrow(arrow) => Question::End {
            column: table.called(lie, arrow.at),
            sign: NoEnd::Arrow {
                is_mixed: arrow.points.is_none(),
                in_cell: !arrow.is_alone,
                text: arrow.text,
            },
        },
    };
    if readings.is_empty() && edits.is_empty() && !all.is_empty() {
        let options = table.options;
        let mut then = settle(text, table, first, all.swap_remove(0))?;
        then.check_that(has_rows, text, options, held)?;
    }
    Ok(Verdict::Open(Some(Box::new(Open {
        question,
        readings,
        more,
        edits,
        names,
        top: Some(Top {
            line: text.line(top),
            is_header: first.is_header,
            known: first.known,
        }),
    }))))
}

/// The line under the first one, where it may name the columns: none of its values is in another
/// row.
fn names_below(table: &Table<'_, '_>) -> Option<usize> {
    let line = table.body.all().next()?;
    let mut below = table.body.all().skip(1);
    let is_value = |value: &[u8]| !value.is_empty() && line.values().any(|name| name == value);
    let has_value_again = below.any(|row| row.values().any(is_value));
    (!has_value_again && may_name(table.body, [0, 1])).then_some(line.record.line)
}

/// The names of the columns that the tables count on, where each has one by which an option can ask
/// for it; else none.
fn named_by(table: &Table<'_, '_>, wanted: &[Wanted]) -> ColumnNames {
    let mut said = Vec::new();
    for one in wanted {
        said.extend(one.ends);
        for claim in &one.counts_on {
            let Claim::Nodes { with, without } = claim else {
                return ColumnNames::default();
            };
            said.extend(with.iter().chain(without));
        }
    }
    let names = table
        .names
        .as_deref()
        .filter(|_| !table.is_short)
        .unwrap_or_default();
    ColumnNames::of_all(names.iter().map(String::as_str), said)
}

/// A table that the text may be, before it has a call.
#[derive(Clone, Debug)]
struct Wanted {
    lie: Lie,
    ends: [usize; 2],
    roles: Roles,
    counts_on: Vec<Claim>,
    /// Whether an arrow says that it is directed.
    is_directed: bool,
}

impl Wanted {
    fn of(table: &Table<'_, '_>, found: &Candidate) -> Self {
        let Candidate { lie, answer, .. } = found;
        let is_short = *lie == Lie::AfterFirst;
        let is_missing = |at: &&usize| found.is_either || !(is_short && **at == 0);
        let without: Vec<usize> = answer.without.iter().filter(is_missing).copied().collect();
        let of_lie = match lie {
            _ if found.is_either => None,
            Lie::Each => None,
            Lie::AfterFirst => Some(Claim::NamesRows { has_cell: false }),
            Lie::BeforeLast if found.may_be_title => Some(Claim::TitleOrNoName),
            Lie::BeforeLast => Some(Claim::LastHasNoName),
        };
        let of_nodes = (!answer.with.is_empty() || !without.is_empty()).then(|| {
            Claim::of_nodes(&answer.with, &without, |at| {
                table.name(*lie, at).is_some_and(has_no_name)
            })
        });
        Self {
            lie: *lie,
            ends: found.ends(),
            roles: answer.table.clone(),
            counts_on: of_lie.into_iter().chain(of_nodes).collect(),
            is_directed: false,
        }
    }

    fn reading(
        &self,
        text: &Text<'_>,
        table: &Table<'_, '_>,
        held: &mut Held<'_>,
    ) -> Result<Option<Reading>, TextError> {
        self.reading_by(text, table, &ColumnNames::default(), held)
    }

    /// It with its call, which asks for the columns by these `names`, else by their places; `None`
    /// where no call gives it, or its rows are of no table.
    fn reading_by(
        &self,
        text: &Text<'_>,
        table: &Table<'_, '_>,
        names: &ColumnNames,
        held: &mut Held<'_>,
    ) -> Result<Option<Reading>, TextError> {
        let place = |at: usize| Some((at + 1).to_string());
        let called = |at: usize| names.get(at).map(str::to_owned).or_else(|| place(at));
        let given = table.options.node_types.as_ref();
        let mut call =
            Call {
                ends: self.ends.map(called),
                node_types: self.roles.node_types.clone().filter(|types| {
                    Some(types) != given && (given.is_some() || self.lie != Lie::Each)
                }),
                ..Call::default()
            };
        let mark = table.body.grid.mark;
        let mut wanted = Expected {
            ends: self.ends,
            others: (self.roles.weight, self.roles.time, self.roles.types),
            mark,
            has_header: table.names.is_some(),
            above: 0,
        };
        if self.lie != Lie::Each {
            // Past a first line that lacks a name no column has one.
            let above = text.below_first(mark);
            call.skip_lines = Some(above);
            call.header = Some(false);
            call.weight = self.roles.weight.and_then(place);
            call.time = self.roles.time.and_then(place);
            call.types = (self.roles.types).map(|types| types.map(|at| (at + 1).to_string()));
            (wanted.has_header, wanted.above) = (false, above);
        }
        let Some(mut offer) = pinned(text, table.options, call, wanted, held)? else {
            return Ok(None);
        };
        let of_names = text.head.direction.map(|says| says.directed);
        let of_names = of_names.or(self.roles.name_direction.then_some(true));
        let is_directed = of_names.or(self.is_directed.then_some(true));
        offer.call.directed = is_directed.filter(|&is| is != offer.then.layout.is_directed());
        Ok(Some(offer.reading(self.counts_on.clone())))
    }
}

/// Puts the table of the two columns beside `arrow` first, and leaves out those that have the arrow as
/// a node, but the one by place. Where a mark of the line ends their values, no call reads them.
fn beside(table: &Table<'_, '_>, all: &[Candidate], arrow: &Arrow, wanted: &mut Vec<Wanted>) {
    let Some(ends) = arrow.beside() else {
        for one in wanted {
            one.counts_on = vec![nodes_at(one.ends)];
        }
        return;
    };
    let lie = all.first().map_or(Lie::Each, |first| first.lie);
    wanted.retain(|one| one.ends != ends);
    for one in wanted.iter_mut().filter(|one| one.counts_on.is_empty()) {
        one.counts_on = vec![nodes_at(one.ends)];
    }
    if ends
        .into_iter()
        .any(|at| mark_after(table.body, at).is_some())
    {
        return;
    }
    let others: Vec<usize> = (0..table.columns).filter(|at| !ends.contains(at)).collect();
    if let Ok(roles) = table.roles(lie, &others) {
        let one = Wanted {
            lie,
            ends,
            roles,
            counts_on: vec![nodes_at(ends)],
            is_directed: arrow.is_directed(),
        };
        let mut place = 0..;
        wanted.retain(|one| place.next() == Some(0) || !one.ends.contains(&arrow.at));
        wanted.insert(0, one);
    }
}

fn nodes_at(ends: [usize; 2]) -> Claim {
    Claim::Nodes {
        with: ends.to_vec(),
        without: Vec::new(),
    }
}
