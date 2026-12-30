// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The tables that a file may be, by which of its columns have the nodes of an edge.
//!
//! The ends are the first two columns that have nodes. A column is in question where it has no
//! name, or where its name or a value is seldom that of a node ([`NoEnd`]): it is never made an end
//! of the edges, nor passed over, by a guess. So [`answers`] gives a table for each answer to the
//! columns in question, and the file is read where one is left. Texts and tables in Parquet share
//! it.

use super::reading::NoEnd;
use crate::text::header::is_type_of;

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

/// The most columns in question for which there are answers: with one more, 46 tables.
const MOST: usize = 8;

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

/// What a column may be to an edge.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Has {
    Nodes,
    /// It has another role, or is asked for as an end.
    ARole,
    /// Nodes, or none, for this sign.
    Question(NoEnd),
}

/// The columns that a form of a closed list passes over (`docs/spec/graph-semantics.md` § 2.3).
#[derive(Clone, Debug, Default)]
pub(crate) struct Passed {
    /// Those that have no name and no value.
    pub(crate) empty: Vec<usize>,
    /// The first one, where it numbers or names the rows.
    pub(crate) rows: bool,
}

/// A table that a file may be.
#[derive(Clone, Debug)]
pub(crate) struct Answer<T> {
    pub(crate) table: T,
    /// The columns in question that are its ends.
    pub(crate) with: Vec<usize>,
    /// Those before its last end that have no nodes in it.
    pub(crate) without: Vec<usize>,
    /// Whether the first column is passed over, since it numbers or names the rows.
    pub(crate) rows: bool,
}

/// The tables that a file may be.
#[derive(Clone, Debug)]
pub(crate) struct Answers<T> {
    /// Those with the fewest columns in question first, but the one of the first two that have a name
    /// where both are; then that of the first two columns, where it is not the first. One that is sure
    /// is alone.
    pub(crate) tables: Vec<Answer<T>>,
    /// The first column in question that would be an end; `None` where the file is read.
    pub(crate) question: Option<(usize, NoEnd)>,
    /// How many are in question, where they are too many for the answers.
    pub(crate) too_many: Option<usize>,
    /// Whether the one table has an end in question, and no other column is left for it.
    pub(crate) is_only: bool,
}

/// The tables of a file of `columns` columns, each of which `has` nodes or may have none, where
/// some are `passed` over. `passing` gives the table whose ends are none of some columns, and fails
/// where fewer than two are left; `ends` gives its two ends.
///
/// The table is read where its ends are in no question, or where no other column is left:
/// `who,score`. Where the column that names the rows leaves fewer than two others, it may be an
/// end, and nothing says that it is.
pub(crate) fn answers<T, E>(
    columns: usize,
    has: impl Fn(usize) -> Has,
    mut passed: Passed,
    passing: impl Fn(&[usize]) -> Result<T, E>,
    ends: impl Fn(&T) -> [usize; 2],
) -> Result<Answers<T>, E> {
    let listed = |passed: &Passed| -> Vec<usize> {
        let rows = passed.rows.then_some(0);
        passed.empty.iter().copied().chain(rows).collect()
    };
    let mut questions = Vec::new();
    let by_place = match passing(&listed(&passed)) {
        Err(_) if passed.rows => {
            passed.rows = false;
            questions.push((0, NoEnd::Blank));
            passing(&passed.empty)?
        }
        table => table?,
    };
    let needs_rows = !questions.is_empty();
    let (others, first_sure) = in_question(columns, has, &listed(&passed), needs_rows);
    questions.extend(others);
    let is_asked = |at: &usize| questions.iter().any(|(asked, _)| asked == at);
    let first_ends = ends(&by_place);
    let question = (questions.iter())
        .find(|(at, _)| first_ends.contains(at))
        .cloned();
    if question.is_none() || questions.len() > MOST {
        let too_many = question.is_some().then_some(questions.len());
        let sure = Answer {
            table: by_place,
            with: Vec::new(),
            without: Vec::new(),
            rows: passed.rows,
        };
        return Ok(Answers {
            tables: match too_many {
                Some(_) => Vec::new(),
                None => vec![sure],
            },
            question,
            too_many,
            is_only: false,
        });
    }
    let asked: Vec<usize> = questions.iter().map(|&(at, _)| at).collect();
    let mut tables: Vec<Answer<T>> = Vec::new();
    for with in choices(&asked) {
        let is_out = |at: &usize| !with.contains(at);
        let out = asked.iter().copied().filter(is_out);
        let Ok(table) = passing(
            &listed(&passed)
                .into_iter()
                .chain(out.clone())
                .collect::<Vec<_>>(),
        ) else {
            continue;
        };
        // A name may still say an end that is to have no nodes.
        let its = ends(&table);
        let is_new = tables.iter().all(|found| ends(&found.table) != its);
        if is_new && asked.iter().all(|at| its.contains(at) == with.contains(at)) {
            let without = out.filter(|&at| at < its[0].max(its[1])).collect();
            tables.push(Answer {
                table,
                with,
                without,
                rows: passed.rows,
            });
        }
    }
    let is_only = tables.len() == 1 && !needs_rows && ends(&tables[0].table) == first_ends;
    let is_signed = |at: usize| {
        let sign = questions.iter().find(|(asked, _)| *asked == at);
        sign.is_some_and(|(_, sign)| *sign != NoEnd::Blank)
    };
    // Two ends that are alike are a sign for one another, as codes with a point at both are.
    let mut first_named = asked.iter().copied().filter(|&at| is_signed(at));
    let first_two = [first_named.next(), first_named.next()];
    if let [Some(source), Some(target)] = first_two
        && first_sure.is_none_or(|sure| target < sure)
        && let Some(at) = tables
            .iter()
            .position(|found| found.with == [source, target])
    {
        tables[..=at].rotate_right(1);
    }
    // The first two columns are what a person tries first.
    let is_by_place = |found: &Answer<T>| ends(&found.table) == first_ends;
    if let Some(at) = tables.iter().skip(1).position(is_by_place) {
        tables[1..=at + 1].rotate_right(1);
    }
    debug_assert!(first_ends.iter().any(is_asked), "an end is in question");
    Ok(Answers {
        tables,
        question: question.filter(|_| !is_only),
        too_many: None,
        is_only,
    })
}

/// The columns in question up to the second that has nodes, or [`MOST`] and one; and the first that
/// has.
fn in_question(
    columns: usize,
    has: impl Fn(usize) -> Has,
    passed: &[usize],
    needs_rows: bool,
) -> (Vec<(usize, NoEnd)>, Option<usize>) {
    let (mut questions, mut sure, mut first) = (Vec::new(), 0, None);
    for at in usize::from(needs_rows)..columns {
        if sure == 2 || questions.len() > MOST {
            break;
        }
        match has(at) {
            _ if passed.contains(&at) => {}
            Has::ARole => {}
            Has::Nodes => {
                sure += 1;
                first.get_or_insert(at);
            }
            Has::Question(sign) => questions.push((at, sign)),
        }
    }
    (questions, first)
}

/// None, each one and each two of the columns `asked`.
fn choices(asked: &[usize]) -> impl Iterator<Item = Vec<usize>> {
    let one = asked.iter().map(|&at| vec![at]);
    let two = (asked.iter().enumerate()).flat_map(|(k, &first)| {
        asked[k + 1..]
            .iter()
            .map(move |&second| vec![first, second])
    });
    std::iter::once(Vec::new()).chain(one).chain(two)
}
