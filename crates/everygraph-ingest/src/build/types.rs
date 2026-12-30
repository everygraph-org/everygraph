// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Of which set of the dictionary each end of a row is: the only one, that of its column, or that
//! of the type that another column gives it.

use super::BuildError;
use crate::ids::{Key, Named};
use crate::table::{Columns, Edges};

/// The most types that the rows of a table give: the build reads the table once for each. A column
/// with more of them is one of the nodes.
pub const MAX_TYPES: usize = 64;

/// The sets of the dictionary of a table.
#[derive(Debug)]
pub(super) enum Sets {
    /// Of a graph without types of node.
    One,
    /// The first of the source and the second of the target of every row, by their types.
    Ends([String; 2]),
    /// One for each type that the rows give, in the order of their names.
    Rows(Vec<String>),
}

impl Sets {
    /// Those of the table with these `columns`, whose rows have the types `found`.
    pub(super) fn of(columns: &Columns, found: Vec<String>) -> Self {
        match &columns.node_types {
            Some(names) => Self::Ends(names.clone()),
            None if found.is_empty() => Self::One,
            None => Self::Rows(found),
        }
    }

    /// Those of the table with these `columns`, whose dictionary has the sets `named`.
    pub(super) fn built<S: everygraph_core::ByteSource>(
        columns: &Columns,
        named: &[Named<'_, S>],
    ) -> Self {
        Self::of(
            columns,
            (named.iter().filter_map(Named::name))
                .map(str::to_owned)
                .collect(),
        )
    }

    /// The names of the types; none without.
    pub(super) fn names(&self) -> &[String] {
        match self {
            Self::One => &[],
            Self::Ends(names) => names,
            Self::Rows(names) => names,
        }
    }

    pub(super) fn count(&self) -> usize {
        self.names().len().max(1)
    }

    /// The end whose identifiers are the keys of the set `set`, where they are those of one end.
    pub(super) fn end(&self, set: usize) -> Option<usize> {
        matches!(self, Self::Ends(_)).then_some(set)
    }

    /// Of which set are the ends of each row of `edges`.
    pub(super) fn of_rows<'e>(&'e self, edges: &Edges<'e>) -> OfRows<'e> {
        let names = match self {
            Self::Rows(names) => &names[..],
            Self::One | Self::Ends(_) => &[],
        };
        OfRows {
            names,
            edges: *edges,
            last: [0, usize::from(matches!(self, Self::Ends(_)))],
        }
    }
}

/// Of which set are the ends of each row of some edges.
pub(super) struct OfRows<'e> {
    /// The types that the rows give; none where every row has the sets of the first.
    names: &'e [String],
    edges: Edges<'e>,
    /// The set of each end of the row before: that of the next one too, as a rule.
    last: [usize; 2],
}

impl OfRows<'_> {
    /// The sets of the source and of the target of `row`.
    ///
    /// # Errors
    ///
    /// [`BuildError::InputChanged`] if its type is one that no row had.
    #[inline]
    pub(super) fn of(&mut self, row: usize) -> Result<[usize; 2], BuildError> {
        let types = self.edges.types.filter(|_| !self.names.is_empty());
        for (types, last) in types.iter().flatten().zip(&mut self.last) {
            let name = types.key(row);
            let is = |set: &str| name == Key::Bytes(set.as_bytes());
            if !is(&self.names[*last]) {
                let found = self.names.iter().position(|set| is(set));
                *last = found.ok_or(BuildError::InputChanged)?;
            }
        }
        Ok(self.last)
    }
}

/// The types that the rows of a table give, as they are met.
#[derive(Debug, Default)]
pub(super) struct Found {
    /// Each with the ends that have it.
    types: Vec<(String, u64)>,
}

impl Found {
    /// Adds the ends of the rows of `edges`, of a table with these `columns`.
    ///
    /// # Errors
    ///
    /// [`BuildError::TooManyTypes`] past [`MAX_TYPES`].
    pub(super) fn add(&mut self, edges: &Edges<'_>, columns: &Columns) -> Result<(), BuildError> {
        for types in edges.types.iter().flatten() {
            let mut last = 0;
            for row in 0..types.len() {
                let Key::Bytes(name) = types.key(row) else {
                    continue;
                };
                let is = |(known, _): &(String, u64)| known.as_bytes() == name;
                if !self.types.get(last).is_some_and(is) {
                    let known = self.types.iter().position(is);
                    last = known.unwrap_or(self.types.len());
                    if known.is_none() {
                        let name = String::from_utf8_lossy(name).into_owned();
                        self.insert((name, 0), columns)?;
                    }
                }
                self.types[last].1 += 1;
            }
        }
        Ok(())
    }

    /// Adds those of `other`, of the same table.
    ///
    /// # Errors
    ///
    /// As [`add`](Self::add).
    pub(super) fn merge(&mut self, other: Self, columns: &Columns) -> Result<(), BuildError> {
        for (name, ends) in other.types {
            match self.types.iter_mut().find(|(known, _)| *known == name) {
                Some((_, known)) => *known += ends,
                None => self.insert((name, ends), columns)?,
            }
        }
        Ok(())
    }

    fn insert(&mut self, found: (String, u64), columns: &Columns) -> Result<(), BuildError> {
        if self.types.len() == MAX_TYPES {
            let columns = columns.types.as_ref().expect("columns give the types");
            return Err(BuildError::TooManyTypes(
                columns.each_ref().map(|column| column.name.clone()),
            ));
        }
        self.types.push(found);
        Ok(())
    }

    /// The types in the order of their names, and the ends that have each.
    pub(super) fn sorted(mut self) -> (Vec<String>, Vec<u64>) {
        self.types.sort_unstable();
        self.types.into_iter().unzip()
    }
}
