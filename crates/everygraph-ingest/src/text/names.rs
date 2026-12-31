// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The names of columns that a refusal keeps. Those of all the columns may take as much memory as
//! the opening of the input, and the message of a refusal opens the input again, to try its ways:
//! so a refusal has a few of them.

use std::fmt;

use everygraph_core::widen;
use everygraph_format::columns::MAX_NAME_BYTES;

use super::options::{Layout, has_no_name, position};

/// The first names of a table that a refusal keeps.
const FIRST: usize = 20;

/// What a name of `len` bytes takes in a list of names: from a page on, a block is whole pages of
/// `page` bytes (`everygraph_io::Heap`); a smaller one has the allocator's own count beside it, and
/// is of 32 bytes at the least, a multiple of 16 (glibc, whose blocks are the largest).
pub(crate) fn name_bytes(len: usize, page: u64) -> u64 {
    let len = widen(len);
    let held = if len < page {
        (len + 8).next_multiple_of(16).max(32)
    } else {
        len.next_multiple_of(page)
    };
    held + widen(size_of::<String>())
}

/// The names of some columns of a table, by their places.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ColumnNames(Vec<(usize, String)>);

impl ColumnNames {
    /// Of a table whose columns have these `names`, those of the columns at the places `at`, from
    /// 0, by which an option asks for them: not a blank one, one that another column has in any
    /// case, one that is a position, one longer than the name of a column of a graph, or one with a
    /// control character, which the shells of Windows read in no form.
    pub fn of<'n>(
        names: impl Iterator<Item = &'n str> + Clone,
        at: impl IntoIterator<Item = usize>,
    ) -> Self {
        let name = |at: usize| {
            let name = names.clone().nth(at)?;
            let is_typed = name.len() <= MAX_NAME_BYTES && !name.contains(char::is_control);
            let is_said = is_typed && !has_no_name(name);
            let mut same = names.clone().filter(|n| n.eq_ignore_ascii_case(name));
            (is_said && name.parse::<usize>().is_err() && same.nth(1).is_none())
                .then(|| (at, name.to_owned()))
        };
        Self(at.into_iter().filter_map(name).collect())
    }

    /// Those of the columns at the places `at`; none where one of these has a blank name or is past
    /// the last name, so that a refusal calls them all by their places.
    pub(crate) fn of_all<'n>(
        names: impl Iterator<Item = &'n str> + Clone,
        mut at: Vec<usize>,
    ) -> Self {
        at.sort_unstable();
        at.dedup();
        let is_blank = |&at: &usize| names.clone().nth(at).is_none_or(has_no_name);
        if at.iter().any(is_blank) {
            Self::default()
        } else {
            Self::of(names, at)
        }
    }

    /// The name by which an option asks for the column at `at`, from 0; `None` where it asks by
    /// the place.
    #[must_use]
    pub fn get(&self, at: usize) -> Option<&str> {
        let (_, name) = self.0.iter().find(|(of, _)| *of == at)?;
        Some(name)
    }
}

/// A column was asked for by a name that no column of the table has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnknownColumn {
    /// The name asked for.
    pub name: String,
    /// The first names that the table has, or the start of each.
    pub first: Vec<String>,
    /// How many names it has.
    pub columns: usize,
    /// Whether what was asked for is names of columns, with commas or plus signs between them.
    pub is_several: bool,
}

impl UnknownColumn {
    /// Of a table whose columns have these `names`, none of which is `name`.
    pub(crate) fn of<'n>(name: &str, names: impl Iterator<Item = &'n str> + Clone) -> Box<Self> {
        const BETWEEN: [char; 2] = [',', '+'];
        let is_one = |part: &str| names.clone().any(|n| n == part.trim());
        Box::new(Self {
            name: name.to_owned(),
            first: first_of(names.clone()),
            columns: names.clone().count(),
            is_several: name.contains(BETWEEN) && name.split(BETWEEN).all(is_one),
        })
    }
}

impl fmt::Display for UnknownColumn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "it has no column named {}", self.name)
    }
}

/// The places that a [`NameTwice`] keeps.
const PLACES: usize = 3;

/// More than one column has the name by which one is looked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NameTwice {
    /// The name.
    pub name: String,
    /// How many columns have it.
    pub columns: usize,
    /// The positions of the first three of them, from 1.
    pub positions: Vec<usize>,
    /// The folders at the last of these positions, as `w=2`: the names of the folders of a Parquet
    /// file come after its columns.
    pub folders: Vec<String>,
    /// The parameter of a read that asks for one of them by its position; `None` where none does.
    pub option: Option<&'static str>,
    /// Those of these positions that are also the name of a column, which the number asks for.
    pub names: Vec<usize>,
}

impl NameTwice {
    /// The parameter of a read that asks for the column at `position` by its number; `None` where none
    /// does.
    #[must_use]
    pub fn option_at(&self, position: usize) -> Option<&'static str> {
        self.option.filter(|_| !self.names.contains(&position))
    }
}

impl fmt::Display for NameTwice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "it has more than one column named {}", self.name)
    }
}

/// The only one of the columns at the places `found`, from 0, those of the `name` that `option`
/// looks for in a table whose columns have these `names`; `None` without one.
///
/// # Errors
///
/// [`NameTwice`] where there are more: a name that may mean two columns is never one of them.
pub(crate) fn only<'n>(
    found: impl Iterator<Item = usize> + Clone,
    (name, option): (&str, Option<&'static str>),
    names: impl Iterator<Item = &'n str>,
) -> Result<Option<usize>, Box<NameTwice>> {
    let mut places = found.clone();
    let first = places.next();
    if places.next().is_none() {
        return Ok(first);
    }
    let positions: Vec<usize> = found.clone().take(PLACES).map(|at| at + 1).collect();
    let names = names.filter_map(position);
    let names = names.filter(|at| positions.contains(at)).collect();
    Err(Box::new(NameTwice {
        name: start(name),
        columns: found.count(),
        positions,
        folders: Vec::new(),
        option,
        names,
    }))
}

/// The first of `names`, or the start of each.
pub(super) fn first_of<'n>(names: impl Iterator<Item = &'n str>) -> Vec<String> {
    names.take(FIRST).map(start).collect()
}

/// `name`, or the start of one longer than the name of a column of a graph.
fn start(name: &str) -> String {
    name[..name.floor_char_boundary(MAX_NAME_BYTES)].to_owned()
}

impl Layout {
    /// The layout as a refusal keeps it, whose header has the names of the two ends, the
    /// [`start`] of the [`FIRST`] ones, and an empty name for any other up to the last of these.
    pub(crate) fn of_refusal(&mut self) -> Box<Self> {
        let ends = [self.source, self.target];
        if let Some(names) = &mut self.header {
            let kept = FIRST.max(ends[0].max(ends[1]) + 1);
            names.truncate(kept);
            for (at, name) in names.iter_mut().enumerate() {
                if !ends.contains(&at) {
                    *name = if at < FIRST {
                        start(name)
                    } else {
                        String::new()
                    };
                }
            }
        }
        Box::new(self.clone())
    }
}
