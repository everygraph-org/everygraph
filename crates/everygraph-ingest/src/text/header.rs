// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What the first line of a table is, a header or a row, and which columns the names of a
//! header make the source and the target.
//!
//! One list of names, [`DIRECTIONS`], says both. [`first_line`] is the one place where a line
//! is taken for a header; the table of its cases is there and in
//! `docs/spec/graph-semantics.md` § 2.3.

use std::fmt;

use super::detect::Line;
use super::head::count;
use super::nameless::is_mark;
use super::names::ColumnNames;
use super::options::{FirstLine, has_no_name};
use super::parse::each_field;
use crate::ids::are_types;

/// The names, in any case, of a source and a target column that say a direction. Those of the
/// first [`PREFIXES`] pairs may go on: `from_account` and `to_account`.
const DIRECTIONS: [(&str, &str); 11] = [
    ("from", "to"),
    ("source", "target"),
    ("src", "dst"),
    ("sender", "receiver"),
    ("payer", "payee"),
    ("buyer", "seller"),
    ("citing", "cited"),
    ("origin", "destination"),
    ("follower", "followed"),
    ("caller", "callee"),
    ("parent", "child"),
];
const PREFIXES: usize = 3;

/// How many columns of a longer name, `from_account`, the other of the pair is looked for: a
/// table with more of them that have none has no pair, so that the time grows with the names and
/// not with their square.
const LONGER: usize = 128;

/// What `name` has after `word`, both in any case: nothing, or a rest that starts with a mark
/// between two words.
fn rest_of<'n>(name: &'n str, word: &str) -> Option<&'n str> {
    let (start, rest) = name.split_at_checked(word.len())?;
    let goes_on = rest.is_empty() || rest.starts_with(['_', '-', ' ', '.']);
    (start.eq_ignore_ascii_case(word) && goes_on).then_some(rest)
}

/// What the header of a file for `neo4j-admin` says that a column has, `:START_ID(User)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Role {
    /// The nodes that the edges leave.
    Start,
    /// The nodes that they come to.
    End,
    /// The nodes of a table of nodes.
    Node,
}

/// What the column `name` has, and the group of its identifiers where it has one: those of two
/// groups are nodes of two types.
fn role_of(name: &str) -> Option<(Role, Option<&str>)> {
    let (_, role) = name.split_once(':')?;
    // More options are after the group: `{label:User}`.
    let role = role.split_once('{').map_or(role, |(role, _)| role).trim();
    let (word, group) = role.split_at(role.find('(').unwrap_or(role.len()));
    let known = [
        ("START_ID", Role::Start),
        ("END_ID", Role::End),
        ("ID", Role::Node),
    ];
    let (_, role) = (known.into_iter()).find(|(known, _)| known.eq_ignore_ascii_case(word))?;
    match group.strip_prefix('(').map(|group| group.strip_suffix(')')) {
        None => Some((role, None)),
        Some(group) => Some((role, Some(group?.trim()))),
    }
}

/// The source and the target among the columns of these `names`, by their roles.
fn ends_by_role<'n>(names: impl Iterator<Item = &'n str> + Clone) -> Option<[usize; 2]> {
    let of = |role| {
        names
            .clone()
            .position(|name| role_of(name).is_some_and(|(is, _)| is == role))
    };
    Some([of(Role::Start)?, of(Role::End)?])
}

/// The types of node of two columns of these names, where the header gives their identifiers two
/// groups. A group without a name, or with one that no type can have, is called after its column.
pub(crate) fn types_by_role(ends: [&str; 2]) -> Option<[String; 2]> {
    const OWN: [&str; 2] = ["START_ID", "END_ID"];
    let [(_, source), (_, target)] = [role_of(ends[0])?, role_of(ends[1])?];
    let groups = [source.unwrap_or(OWN[0]), target.unwrap_or(OWN[1])];
    let names = if are_types(&groups) { groups } else { OWN };
    (source != target).then(|| names.map(str::to_owned))
}

/// The columns that give the type of node of the `ends` of each row, as an export writes them: each
/// before its end, `source_type` before `source`.
pub(crate) fn types_before<'n>(
    ends: [usize; 2],
    names: impl Iterator<Item = &'n str> + Clone,
) -> Option<[usize; 2]> {
    let before = |end: usize| {
        let at = end.checked_sub(1)?;
        is_type_of(names.clone().nth(at)?, names.clone().nth(end)?).then_some(at)
    };
    Some([before(ends[0])?, before(ends[1])?])
}

/// Whether a column of this `name` gives the type of each node in the column `nodes`: `user_type` of
/// `user`.
pub(super) fn is_type_of(name: &str, nodes: &str) -> bool {
    rest_of(name, nodes).is_some_and(|rest| rest.eq_ignore_ascii_case("_type"))
}

/// The column of these `names` that has the nodes of a table of nodes, where none has the ends of an
/// edge.
pub(crate) fn of_nodes<'n>(names: impl Iterator<Item = &'n str> + Clone) -> Option<&'n str> {
    let is_node = |name: &&str| role_of(name).is_some_and(|(role, _)| role == Role::Node);
    names
        .clone()
        .find(is_node)
        .filter(|_| pairs(names).next().is_none())
}

/// Whether two columns of these names say a direction, from the source to the target.
pub(crate) fn say_direction(source: &str, target: &str) -> bool {
    if ends_by_role([source, target].into_iter()) == Some([0, 1]) {
        return true;
    }
    DIRECTIONS.iter().enumerate().any(|(k, &(from, to))| {
        let rests = rest_of(source, from).zip(rest_of(target, to));
        rests.is_some_and(|(a, b)| a.eq_ignore_ascii_case(b) && (a.is_empty() || k < PREFIXES))
    })
}

/// The pairs of columns of these `names` that say a direction: by their [`Role`]s, then in the order
/// of [`DIRECTIONS`], the exact names first.
fn pairs<'n>(
    names: impl Iterator<Item = &'n str> + Clone,
) -> impl Iterator<Item = [usize; 2]> + Clone {
    let by_role = ends_by_role(names.clone());
    let named = names.clone();
    let named = move |name: &str| named.clone().position(|n| n.eq_ignore_ascii_case(name));
    let longer = move |(from, to): (&'static str, &'static str)| {
        let columns = names.clone();
        (names.clone().enumerate())
            .filter_map(move |(at, name)| {
                Some((at, rest_of(name, from).filter(|r| !r.is_empty())?))
            })
            .take(LONGER)
            .filter_map(move |(at, rest)| {
                let same =
                    |name: &str| rest_of(name, to).is_some_and(|r| r.eq_ignore_ascii_case(rest));
                Some([at, columns.clone().position(same)?])
            })
    };
    let named_pairs = (DIRECTIONS.into_iter())
        .filter_map(move |(from, to)| Some([named(from)?, named(to)?]))
        .chain(DIRECTIONS.into_iter().take(PREFIXES).flat_map(longer));
    by_role.into_iter().chain(named_pairs)
}

/// The pair of columns of these `names` that says a direction and has the column `at`.
fn pair_of<'n>(names: impl Iterator<Item = &'n str> + Clone, at: usize) -> Option<[usize; 2]> {
    if let Some(ends) = ends_by_role(names.clone()).filter(|ends| ends.contains(&at)) {
        return Some(ends);
    }
    let name = names.clone().nth(at)?;
    DIRECTIONS.iter().enumerate().find_map(|(k, &(from, to))| {
        let other = |own: &str, other: &str| {
            let rest = rest_of(name, own).filter(|rest| rest.is_empty() || k < PREFIXES)?;
            let same = |n: &str| rest_of(n, other).is_some_and(|r| r.eq_ignore_ascii_case(rest));
            names.clone().position(same)
        };
        let target = other(from, to).map(|target| [at, target]);
        target.or_else(|| other(to, from).map(|source| [source, at]))
    })
}

/// Where the source and the target columns are, `asked` being those asked for: at a pair of
/// columns whose `names` say a direction, the one that holds a column asked for before another,
/// else the first two that are not `passed` over. A column that was not asked for is never the one
/// that was: it is then the other of the pair. Nor is it one that `has_other_role`. An end for
/// which no column is left is past the last column, and the opening is refused.
pub(crate) fn source_and_target<'n>(
    asked: [Option<usize>; 2],
    has_other_role: impl Fn(usize) -> bool,
    passed: &[usize],
    names: impl Iterator<Item = &'n str> + Clone,
) -> [usize; 2] {
    let is_asked = |at: &usize| asked.contains(&Some(*at));
    let free = |at: &usize| is_asked(at) || !has_other_role(*at);
    let is_free = |pair: &[usize; 2]| pair.iter().all(free);
    let of_asked = (asked.into_iter().flatten()).filter_map(|at| pair_of(names.clone(), at));
    let [source, target] = (of_asked.chain(pairs(names.clone())))
        .find(is_free)
        .unwrap_or_else(|| {
            let mut columns = (0..).filter(|at| is_asked(at) || !passed.contains(at) && free(at));
            std::array::from_fn(|_| columns.next().expect("the columns are without end"))
        });
    let or = |asked: Option<usize>, own, other, taken| {
        asked.unwrap_or(if taken == Some(own) { other } else { own })
    };
    [
        or(asked[0], source, target, asked[1]),
        or(asked[1], target, source, asked[0]),
    ]
}

/// The columns of these `names` that two `types` of node are called after, each the only one of its
/// name: the source and the target in the order of the types, but where the names say the opposite
/// direction. `None` where one of the two is not there, or is not free.
pub(crate) fn ends_of_types<'n>(
    types: &[String; 2],
    has_other_role: impl Fn(usize) -> bool,
    names: impl Iterator<Item = &'n str> + Clone,
) -> Option<[usize; 2]> {
    let named = |of_type: &String| {
        let same = |(_, name): &(usize, &str)| name.eq_ignore_ascii_case(of_type);
        let mut found = names.clone().enumerate().filter(same);
        let one = found.next()?;
        (found.next().is_none() && !has_other_role(one.0)).then_some(one)
    };
    let [(source, of_source), (target, of_target)] = [named(&types[0])?, named(&types[1])?];
    (source != target).then(|| match say_direction(of_target, of_source) {
        true => [target, source],
        false => [source, target],
    })
}

/// A type of node for one end of the edges that has the name of another column.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CrossedType {
    /// The name of that column.
    pub column: String,
    /// What it is read as; `None` where it is no end, no weight and no time.
    pub role: Option<&'static str>,
    /// Whether the type is that of the sources.
    pub of_source: bool,
    /// The names of types that these columns can have, where the ends have names for them.
    pub right: Option<[String; 2]>,
    /// The places of the source and of the target, from 0.
    pub ends: [usize; 2],
    /// The names of these two.
    pub names: ColumnNames,
}

impl fmt::Display for CrossedType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let column = &self.column;
        let end = if self.of_source { "source" } else { "target" };
        match self.role {
            Some(role) => write!(f, "its {role} is the column {column}")?,
            None => write!(f, "its column {column} is no end of an edge")?,
        }
        write!(f, ", and the type of the {end} is named {column}")
    }
}

/// The types of node of the `ends`, the source and the target among the columns `names`, `types`
/// being those given: in that order, or in the other where no end was `asked` for and
/// [`ends_of_types`] followed the direction of the names. `others` are the weight and the time. An
/// end that was not asked for has no type with the name of any other column: that may be the end
/// that was meant.
pub(crate) fn types_of_ends<'n>(
    types: &[String; 2],
    (ends, others): ([usize; 2], [Option<usize>; 2]),
    names: impl Iterator<Item = &'n str> + Clone,
    asked: [bool; 2],
) -> Result<[String; 2], Box<CrossedType>> {
    let is = |of_type: &str, at: usize| {
        let mut name = names.clone().skip(at);
        name.next()
            .is_some_and(|name| name.eq_ignore_ascii_case(of_type))
    };
    let [source, target] = types;
    let is_of_other =
        [0, 1].map(|end| is(&types[end], ends[1 - end]) && !is(&types[end], ends[end]));
    if is_of_other == [true; 2] && asked == [false; 2] {
        return Ok([target.clone(), source.clone()]);
    }
    let roles = |end: usize| {
        [
            (Some(ends[1 - end]), ["target", "source"][end]),
            (others[0], "weight"),
            (others[1], "time"),
        ]
    };
    // A name goes to its own column; one that no column has, to the end that is left.
    let own = |end: usize| types.iter().find(|name| is(name, ends[end]));
    let is_free = |name: &&String| {
        names
            .clone()
            .all(|column| !column.eq_ignore_ascii_case(name))
    };
    let is_crossed = |&end: &usize| !is(&types[end], ends[end]);
    let of_role = [0, 1].into_iter().filter(is_crossed).find_map(|end| {
        let mut roles = roles(end).into_iter();
        let role = roles.find(|(at, _)| at.is_some_and(|at| is(&types[end], at)))?;
        Some((end, Some(role.1)))
    });
    let of_no_end = || {
        let mut found = [0, 1].into_iter().filter(is_crossed);
        let end = found.find(|&end| !asked[end] && !is_free(&&types[end]))?;
        Some((end, None))
    };
    let Some((of, role)) = of_role.or_else(of_no_end) else {
        return Ok(types.clone());
    };
    let right = [0, 1].map(|end| {
        let left = || own(1 - end).map(|_| &types[1 - end]);
        let free = Some(&types[end])
            .filter(is_free)
            .or_else(|| left().filter(is_free));
        let name = own(end).or(free).map(String::as_str);
        name.or_else(|| names.clone().nth(ends[end]))
            .unwrap_or_default()
    });
    Err(Box::new(CrossedType {
        column: types[of].clone(),
        role,
        of_source: of == 0,
        right: are_types(&right).then(|| right.map(str::to_owned)),
        ends,
        names: ColumnNames::of(names, ends),
    }))
}

/// The types of node of the source and of the target as [`types_of_ends`] gives them; where it
/// refuses them for the role of a column, those that its message offers, if any. Each answer gives
/// both ends, so the name of a column that is no end is then a type as any other.
pub(crate) fn types_in_order<'n>(
    types: &[String; 2],
    columns: ([usize; 2], [Option<usize>; 2]),
    names: impl Iterator<Item = &'n str> + Clone,
    asked: [bool; 2],
) -> [String; 2] {
    types_of_ends(types, columns, names, asked).unwrap_or_else(|crossed| {
        let right = crossed.right.filter(|_| crossed.role.is_some());
        right.unwrap_or_else(|| types.clone())
    })
}

/// What the first of the records `lines` is, whether a header and how that is known, the fields
/// separated by `delimiter`; `only` when the text has no other. `named` holds the names of the
/// columns asked for, and `ends` the places of the source and the target when there is no
/// header. The first case that holds decides. Beside a word it is a guess, but for a header of
/// the cases 1 and 5 without a figure:
///
/// 1. It has a name that says a role or a direction, or it is made of the names asked for: a
///    header.
/// 2. It has a figure, a number or a date, and no word: a row.
/// 3. It is the only line, its quotes are out of place, or one of its ends is a figure: a row.
/// 4. One of its ends is an end of a row too, or a column has one mark in it and in every row, as
///    the `->` of `anna -> bruno`: a row.
/// 5. It has a word in a column where every row has a figure, or no digit where every row has
///    one: a header.
/// 6. An end of it has a digit where that end of a row has one, as in `user1`, and none of its
///    ends is empty: a row.
/// 7. It has a figure: a row.
/// 8. Else its words do not say it: a header where a mark separates the fields, which is what a
///    program writes, and a row where blanks do, which is what a person writes.
pub(super) fn first_line<'a>(
    mut lines: impl Iterator<Item = &'a [u8]>,
    delimiter: Option<u8>,
    only: bool,
    named: &[&str],
    ends: [usize; 2],
) -> (bool, FirstLine) {
    let line = lines.next().unwrap_or_default();
    let first = fields_of(line, delimiter);
    if is_of_names(line, delimiter, only, named) {
        return (true, FirstLine::Sure);
    }
    let has_figure = first.iter().any(|value| is_figure(value));
    if has_figure && !first.iter().any(|value| is_word(value)) {
        return (false, FirstLine::Sure);
    }
    let is_figure_at = |&end: &usize| first.get(end).is_some_and(|value| is_figure(value));
    if only || count(line, delimiter).is_none() || ends.iter().any(is_figure_at) {
        return (false, FirstLine::Guessed);
    }
    let digit = |value: &[u8]| value.iter().any(u8::is_ascii_digit);
    let (mut end_again, mut every_digit) = (false, true);
    // Of each column: whether every row has a figure, some row one, and an end a digit.
    let mut figures = vec![(true, false); first.len()];
    let mut end_digit = false;
    let mut same_mark: Vec<bool> = first.iter().map(|value| is_mark(value)).collect();
    for line in lines {
        every_digit &= digit(line);
        for (at, value) in fields_of(line, delimiter).iter().enumerate() {
            if first.get(at).is_some_and(|mark| mark != value) {
                same_mark[at] = false;
            }
            if ends.contains(&at) && !value.is_empty() {
                let is_first = |&end: &usize| first.get(end).is_some_and(|name| name == value);
                end_again |= ends.iter().any(is_first);
                end_digit |= digit(value) && first.get(at).is_some_and(|name| digit(name));
            }
            if let Some((every, some)) = figures.get_mut(at).filter(|_| !is_none(value)) {
                *every &= is_figure(value);
                *some = true;
            }
        }
    }
    let words_over_figures =
        (first.iter().zip(&figures)).any(|(name, &(every, some))| every && some && is_word(name));
    // Without an end it is no valid row, and `user1,,` may be names.
    let lacks_end = (ends.iter()).any(|&end| first.get(end).is_some_and(|value| value.is_empty()));
    if end_again || same_mark.contains(&true) || end_digit && !words_over_figures && !lacks_end {
        (false, FirstLine::Guessed)
    } else if has_figure {
        (words_over_figures, FirstLine::Guessed)
    } else if words_over_figures || every_digit && !digit(line) {
        (true, FirstLine::Sure)
    } else {
        (delimiter.is_some(), FirstLine::Guessed)
    }
}

/// The first case of [`first_line`]: whether a word of `line` is a name, whatever is under it.
pub(super) fn is_of_names(line: &[u8], delimiter: Option<u8>, only: bool, named: &[&str]) -> bool {
    let fields = fields_of(line, delimiter);
    has_known_name(&fields) || is_named(&fields, only, named)
}

/// The columns that the first of `lines` names, and the place of the first that names every
/// one, when the lines before it are a title: they leave out all names but one, or two or more
/// beside that of the first column, which pandas leaves out for its index, and that line has a
/// word for each column, or is a header by [`first_line`] with these `ends`.
pub(super) fn under_title<'a>(
    mut lines: impl Iterator<Item = &'a [u8]> + Clone,
    delimiter: Option<u8>,
    ends: [usize; 2],
) -> Option<(usize, usize)> {
    let has = |fields: &[&[u8]]| fields.iter().filter(|value| !value.is_empty()).count();
    let first = fields_of(lines.next()?, delimiter);
    let named = has(&first);
    if first.len() < 2
        || has_known_name(&first)
        || !(named == 1 || has(first.get(1..)?) + 2 < first.len())
    {
        return None;
    }
    let (at, line) = (1..).zip(lines.clone()).find(|(_, line)| {
        let fields = fields_of(line, delimiter);
        has(&fields) == fields.len()
    })?;
    let words = fields_of(line, delimiter);
    let is_header = words.len() == first.len()
        && (!words.iter().any(|value| is_figure(value))
            || first_line(lines.skip(at - 1), delimiter, false, &[], ends).0);
    is_header.then_some((named, at))
}

/// Whether `line` may be the names of all the columns but one of the `rows` under it, each of which
/// has a field more: it `is_header`, or one of its fields is no figure, or it numbers the columns
/// from 0 over rows that are numbered from 0, as pandas writes a table without names.
pub(super) fn is_short(
    line: &[u8],
    rows: &[Line<'_>],
    delimiter: Option<u8>,
    is_header: bool,
) -> bool {
    let Some(names) = count(line, delimiter).filter(|&names| names > 1) else {
        return false;
    };
    let has_one_more = |row: &Line<'_>| count(row.text, delimiter) == Some(names + 1);
    if rows.is_empty() || !rows.iter().all(has_one_more) {
        return false;
    }
    let numbers = |fields: &mut dyn Iterator<Item = &[u8]>| {
        (0..).zip(fields).all(|(at, field): (usize, _)| {
            std::str::from_utf8(field).is_ok_and(|field| field == at.to_string())
        })
    };
    let fields = fields_of(line, delimiter);
    let mut firsts = rows.iter().map(|row| fields_of(row.text, delimiter)[0]);
    is_header
        || fields.iter().any(|value| !is_figure(value))
        || rows.len() > 1 && numbers(&mut fields.iter().copied()) && numbers(&mut firsts)
}

/// The columns that are looked at, whose memory no ledger holds.
pub(super) const COLUMNS: usize = 128;

/// The first [`COLUMNS`] fields of `line`, those before the fault of a malformed one.
fn fields_of(line: &[u8], delimiter: Option<u8>) -> Vec<&[u8]> {
    let fields = count(line, delimiter).unwrap_or(COLUMNS);
    let mut fields = Vec::with_capacity(fields.min(COLUMNS));
    let _ = each_field(line, delimiter, |field| {
        if fields.len() < COLUMNS {
            fields.push(field.value(line));
        }
    });
    fields
}

/// Whether the fields of `line`, which `delimiter` separates, name both ends of an edge: a whole
/// pair of names that say a direction, or both of those `asked` for.
pub(super) fn names_ends(line: &[u8], delimiter: Option<u8>, asked: [Option<&str>; 2]) -> bool {
    let fields = fields_of(line, delimiter);
    let is_there = |asked: Option<&str>| {
        asked.is_some_and(|name| {
            let name = name.as_bytes();
            fields.iter().any(|field| field.eq_ignore_ascii_case(name))
        })
    };
    says_pair(&fields) || asked.into_iter().all(is_there)
}

/// Whether two of `fields` are a pair of names that say a direction.
fn says_pair(fields: &[&[u8]]) -> bool {
    let names = fields
        .iter()
        .map(|name| std::str::from_utf8(name).unwrap_or_default());
    pairs(names).next().is_some()
}

/// Whether a field of the line `first` is a name that no value is: `weight`, a name of the three
/// pairs that programs write, or `Unnamed: 0`, which pandas gives a blank cell of a header. Another
/// pair of [`DIRECTIONS`] is one when it is whole: `child` alone is a word.
fn has_known_name(first: &[&[u8]]) -> bool {
    let alone = DIRECTIONS[..PREFIXES]
        .iter()
        .flat_map(|&(from, to)| [from, to]);
    let mut alone = alone.chain(["weight", "time"]);
    let has = |name: &str| {
        first
            .iter()
            .any(|v| v.eq_ignore_ascii_case(name.as_bytes()))
    };
    let of_pandas = |name: &str| !name.trim().is_empty() && has_no_name(name);
    let mut names = first
        .iter()
        .filter_map(|name| std::str::from_utf8(name).ok());
    alone.any(has)
        || names.any(|name| role_of(name).is_some() || of_pandas(name))
        || says_pair(first)
}

/// Whether the line `first` is made of the names `named`: it has one of them, when it is the
/// `only` line; else its fields are exactly these, or one of them is not a number. Any other line
/// of numbers is a row, as in a text without a header; a line of words may be either, and is
/// taken as a header so that a name it lacks is refused with the names it has.
fn is_named(first: &[&[u8]], only: bool, named: &[&str]) -> bool {
    let same = |value: &[u8], name: &str| value.eq_ignore_ascii_case(name.as_bytes());
    let holds = |name: &&str| first.iter().any(|value| same(value, name));
    if only {
        return named.iter().any(holds);
    }
    let is_one = |value: &&[u8]| named.iter().any(|name| same(value, name));
    !named.is_empty()
        && (first.iter().any(|value| !is_number(value))
            || named.iter().all(holds) && first.iter().all(is_one))
}

/// Whether a value is a figure and no name: a number, a date, an amount with its mark.
fn is_figure(value: &[u8]) -> bool {
    let letters = value.iter().any(u8::is_ascii_alphabetic);
    value.iter().any(u8::is_ascii_digit) && (!letters || is_number(value))
}

/// Whether a value stands for none: it is empty, or what a program writes for that.
pub(super) fn is_none(value: &[u8]) -> bool {
    const NONE: [&str; 12] = [
        "", "-", "?", "na", "n/a", "#n/a", "n.a.", "n.d.", "nan", "null", "none", "\\n",
    ];
    NONE.iter()
        .any(|none| value.eq_ignore_ascii_case(none.as_bytes()))
}

/// Whether a value may be a name: it is no figure and does not stand for none.
fn is_word(value: &[u8]) -> bool {
    !is_none(value) && !is_figure(value)
}

/// Whether a field is a number, or a hexadecimal one after `0x`.
fn is_number(field: &[u8]) -> bool {
    let hex = field
        .strip_prefix(b"0x")
        .or_else(|| field.strip_prefix(b"0X"))
        .is_some_and(|h| !h.is_empty() && h.iter().all(u8::is_ascii_hexdigit));
    hex || std::str::from_utf8(field).is_ok_and(|t| t.trim().parse::<f64>().is_ok())
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::source_and_target;

    /// The names are read a number of times that does not grow with them, also where each
    /// starts as one of a pair and none has the other.
    #[test]
    fn the_names_of_a_wide_table_are_read_a_few_times() {
        for columns in [1_000, 40_000] {
            let names: Vec<String> = (0..columns).map(|k| format!("from_{k}")).collect();
            for asked in [[None; 2], [Some(columns / 2), None]] {
                let looked_at = Cell::new(0);
                let read = names.iter().map(String::as_str);
                let read = read.inspect(|_| looked_at.set(looked_at.get() + 1));
                let ends = source_and_target(asked, |_| false, &[], read);
                let expected = if asked[0].is_some() {
                    [columns / 2, 1]
                } else {
                    [0, 1]
                };
                assert_eq!(ends, expected);
                assert!(looked_at.get() <= 1_000 * columns, "{}", looked_at.get());
            }
        }
    }
}
