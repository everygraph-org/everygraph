// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Which columns the names of a header make the source and the target, and the types of their nodes.
//!
//! One list of names, [`DIRECTIONS`], says them, and that a line is a header.

use std::fmt;

use super::names::{ColumnNames, NameTwice, only};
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

impl Role {
    /// How the name of its column ends.
    const fn name(self) -> &'static str {
        match self {
            Self::Start => ":START_ID",
            Self::End => ":END_ID",
            Self::Node => ":ID",
        }
    }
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

/// The place of the first of the `columns` whose name `is` one that is looked for.
fn first_named<'n>(
    mut columns: impl Iterator<Item = (usize, &'n str)>,
    is: impl Fn(&str) -> bool,
) -> Option<usize> {
    columns.find(|(_, name)| is(name)).map(|(at, _)| at)
}

/// The source and the target among the `columns`, by the roles in their names.
fn ends_by_role<'n>(columns: impl Iterator<Item = (usize, &'n str)> + Clone) -> Option<[usize; 2]> {
    let of = |role| {
        first_named(columns.clone(), |name| {
            role_of(name).is_some_and(|(is, _)| is == role)
        })
    };
    Some([of(Role::Start)?, of(Role::End)?])
}

/// Refuses the column `at`, taken for its name as what `option` asks for, where another of the
/// `columns` has the same name, in any case, or the same role in it. `names` are those of all.
pub(crate) fn check_only<'n>(
    (at, option): (usize, &'static str),
    columns: impl Iterator<Item = (usize, &'n str)> + Clone,
    names: impl Iterator<Item = &'n str>,
) -> Result<(), Box<NameTwice>> {
    let Some((_, own)) = columns.clone().find(|&(place, _)| place == at) else {
        return Ok(());
    };
    let role = |name: &str| role_of(name).map(|(role, _)| role);
    let of_role = role(own);
    let same = |name: &str| match of_role {
        Some(_) => role(name) == of_role,
        None => name.eq_ignore_ascii_case(own),
    };
    let name = match of_role {
        Some(role) => role.name(),
        None => own,
    };
    let found = columns.filter(|(_, name)| same(name)).map(|(at, _)| at);
    only(found, (name, Some(option)), names).map(drop)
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
    names.clone().find(is_node).filter(|_| !says_pair(names))
}

/// Whether two columns of these names say a direction, from the source to the target.
pub(crate) fn say_direction(source: &str, target: &str) -> bool {
    if ends_by_role([source, target].into_iter().enumerate()) == Some([0, 1]) {
        return true;
    }
    DIRECTIONS.iter().enumerate().any(|(k, &(from, to))| {
        let rests = rest_of(source, from).zip(rest_of(target, to));
        rests.is_some_and(|(a, b)| a.eq_ignore_ascii_case(b) && (a.is_empty() || k < PREFIXES))
    })
}

/// The pairs of the `columns` whose names say a direction, the first of each name: by their
/// [`Role`]s, then in the order of [`DIRECTIONS`], the exact names first.
fn pairs<'n>(
    columns: impl Iterator<Item = (usize, &'n str)> + Clone,
) -> impl Iterator<Item = [usize; 2]> + Clone {
    let by_role = ends_by_role(columns.clone());
    let all = columns.clone();
    let named = move |name: &str| first_named(all.clone(), |n| n.eq_ignore_ascii_case(name));
    let longer = move |(from, to): (&'static str, &'static str)| {
        let all = columns.clone();
        (columns.clone())
            .filter_map(move |(at, name)| {
                Some((at, rest_of(name, from).filter(|r| !r.is_empty())?))
            })
            .take(LONGER)
            .filter_map(move |(at, rest)| {
                let same =
                    |name: &str| rest_of(name, to).is_some_and(|r| r.eq_ignore_ascii_case(rest));
                Some([at, first_named(all.clone(), same)?])
            })
    };
    let named_pairs = (DIRECTIONS.into_iter())
        .filter_map(move |(from, to)| Some([named(from)?, named(to)?]))
        .chain(DIRECTIONS.into_iter().take(PREFIXES).flat_map(longer));
    by_role.into_iter().chain(named_pairs)
}

/// The pair of the `columns` whose names say a direction and that has the column `at`.
fn pair_of<'n>(
    columns: impl Iterator<Item = (usize, &'n str)> + Clone,
    at: usize,
) -> Option<[usize; 2]> {
    if let Some(ends) = ends_by_role(columns.clone()).filter(|ends| ends.contains(&at)) {
        return Some(ends);
    }
    let (_, name) = columns.clone().find(|&(place, _)| place == at)?;
    DIRECTIONS.iter().enumerate().find_map(|(k, &(from, to))| {
        let other = |own: &str, other: &str| {
            let rest = rest_of(name, own).filter(|rest| rest.is_empty() || k < PREFIXES)?;
            let same = |n: &str| rest_of(n, other).is_some_and(|r| r.eq_ignore_ascii_case(rest));
            first_named(columns.clone(), same)
        };
        let target = other(from, to).map(|target| [at, target]);
        target.or_else(|| other(to, from).map(|source| [source, at]))
    })
}

/// The parameters of a read that ask for the two ends.
const ENDS: [&str; 2] = ["source", "target"];

/// Where the source and the target columns are, `asked` being those asked for: at a pair of
/// columns whose `names` say a direction, the one that holds a column asked for before another,
/// else [by their place](ends_by_place). A column that `has_other_role` is none of the pair.
///
/// # Errors
///
/// [`NameTwice`] where an end is that column of the pair for its name, and another has the same.
pub(crate) fn source_and_target<'n>(
    asked: [Option<usize>; 2],
    has_other_role: impl Fn(usize) -> bool,
    passed: &[usize],
    names: impl Iterator<Item = &'n str> + Clone,
) -> Result<[usize; 2], Box<NameTwice>> {
    let is_asked = |at: usize| asked.contains(&Some(at));
    let columns =
        (names.clone().enumerate()).filter(|&(at, _)| is_asked(at) || !has_other_role(at));
    let of_asked = (asked.into_iter().flatten()).filter_map(|at| pair_of(columns.clone(), at));
    let Some(pair) = of_asked.chain(pairs(columns.clone())).next() else {
        return Ok(ends_by_place(asked, has_other_role, passed));
    };
    let ends = with_asked(asked, pair);
    for end in [0, 1].into_iter().filter(|&end| asked[end].is_none()) {
        let columns = columns.clone().filter(|&(at, _)| !is_asked(at));
        check_only((ends[end], ENDS[end]), columns, names.clone())?;
    }
    Ok(ends)
}

/// The source and the target where no names say them, `asked` being those asked for: the first two
/// columns that have no other role and are not `passed` over. An end for which no column is left is
/// past the last column, and the opening is refused.
pub(crate) fn ends_by_place(
    asked: [Option<usize>; 2],
    has_other_role: impl Fn(usize) -> bool,
    passed: &[usize],
) -> [usize; 2] {
    let is_left = |at: &usize| !passed.contains(at) && !has_other_role(*at);
    let mut columns = (0..).filter(|at| asked.contains(&Some(*at)) || is_left(at));
    let first = std::array::from_fn(|_| columns.next().expect("the columns are without end"));
    with_asked(asked, first)
}

/// The two ends: those `asked` for, and for one that was not, its own of the `pair`, or the other
/// where its own was asked for as the other end.
fn with_asked(asked: [Option<usize>; 2], pair: [usize; 2]) -> [usize; 2] {
    let is_taken = |end: usize| asked[1 - end] == Some(pair[end]);
    [0, 1].map(|end| asked[end].unwrap_or(pair[if is_taken(end) { 1 - end } else { end }]))
}

/// The columns of these `names` that two `types` of node are called after: the source and the target
/// in the order of the types, but where the names say the opposite direction. `None` where one of
/// the two is not there, or has another role.
///
/// # Errors
///
/// [`NameTwice`] where both are there, and one name is that of two columns.
pub(crate) fn ends_of_types<'n>(
    types: &[String; 2],
    has_other_role: impl Fn(usize) -> bool,
    names: impl Iterator<Item = &'n str> + Clone,
) -> Result<Option<[usize; 2]>, Box<NameTwice>> {
    let columns = (names.clone().enumerate()).filter(|&(at, _)| !has_other_role(at));
    let of_type = |of: &String| first_named(columns.clone(), |name| name.eq_ignore_ascii_case(of));
    let (Some(source), Some(target)) = (of_type(&types[0]), of_type(&types[1])) else {
        return Ok(None);
    };
    let ends = match say_direction(&types[1], &types[0]) {
        true => [target, source],
        false => [source, target],
    };
    for (at, option) in ends.into_iter().zip(ENDS) {
        check_only((at, option), columns.clone(), names.clone())?;
    }
    Ok((source != target).then_some(ends))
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

/// Whether two of these `names` are a pair that says a direction.
pub(super) fn says_pair<'n>(names: impl Iterator<Item = &'n str> + Clone) -> bool {
    pairs(names.enumerate()).next().is_some()
}

/// Whether `name` says a role in the header of a file for `neo4j-admin`.
pub(super) fn says_role(name: &str) -> bool {
    role_of(name).is_some()
}

/// Whether `name` is one that no value is: `weight`, `time`, or one of the [`PREFIXES`] pairs that
/// programs write.
pub(super) fn is_known(name: &str) -> bool {
    let of_pairs = DIRECTIONS[..PREFIXES]
        .iter()
        .flat_map(|&(from, to)| [from, to]);
    let mut known = of_pairs.chain(["weight", "time"]);
    known.any(|known| known.eq_ignore_ascii_case(name))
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
                let ends = source_and_target(asked, |_| false, &[], read).unwrap();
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
