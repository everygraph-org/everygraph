// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Which column has which role in a table: the two ends, the weight, the time, the types and the
//! columns that are kept.

use crate::text::header::{
    ends_of_types, say_direction, source_and_target, types_before, types_by_role, types_in_order,
};
use crate::text::options::{column_at, position};
use crate::text::{TextError, TextOptions, UnknownColumn};

/// Where the columns that are asked for are, and the two ends.
#[derive(Clone, Debug)]
pub(super) struct Roles {
    pub(super) ends: [usize; 2],
    /// Which of the two were asked for.
    pub(super) asked: [Option<usize>; 2],
    pub(super) weight: Option<usize>,
    pub(super) time: Option<usize>,
    pub(super) types: Option<[usize; 2]>,
    pub(super) extra: Vec<usize>,
    /// Whether the names of the ends say a direction.
    pub(super) name_direction: bool,
    /// The types of node of the source and of the target, where the caller or the header gives two.
    pub(super) node_types: Option<[String; 2]>,
}

impl Roles {
    /// Those that `options` ask for in a table of `columns` columns with these `names`, where there
    /// is a header; the ends are none of those `passed` over.
    ///
    /// # Errors
    ///
    /// The refusal of a column that is not there, or of a table with fewer than two for the ends.
    pub(super) fn of<'n>(
        options: &TextOptions,
        names: Option<impl Iterator<Item = &'n str> + Clone>,
        columns: usize,
        passed: &[usize],
    ) -> Result<Self, TextError> {
        let resolve = |asked: &String| resolve(asked, names.clone(), columns);
        let optional = |asked: &Option<String>| asked.as_ref().map(resolve).transpose();
        let mut asked = [optional(&options.source)?, optional(&options.target)?];
        let (weight, time) = (optional(&options.weight)?, optional(&options.time)?);
        let types = options.types.as_ref();
        let types =
            types.map(|[source, target]| Ok::<_, TextError>([resolve(source)?, resolve(target)?]));
        let types = types.transpose()?;
        let extra = (options.extra.iter().map(resolve)).collect::<Result<Vec<_>, _>>()?;
        let given = names.into_iter().flatten();
        let is_other = |at| [weight, time].contains(&Some(at)) || extra.contains(&at);
        let has_other_role = |at| is_other(at) || types.is_some_and(|types| types.contains(&at));
        if let Some(types) = options.node_types.as_ref().filter(|_| asked == [None; 2])
            && let Some(ends) = ends_of_types(types, has_other_role, given.clone())
        {
            asked = ends.map(Some);
        }
        let ends = source_and_target(asked, has_other_role, passed, given.clone());
        if let Some(at) = ends.into_iter().find(|&at| at >= columns) {
            return Err(match columns {
                0 | 1 => TextError::BeyondColumns {
                    position: at + 1,
                    columns,
                },
                _ => TextError::NoColumnLeft(columns),
            });
        }
        let types = types.or_else(|| {
            let found = types_before(ends, given.clone());
            let is_free = |types: &[usize; 2]| !types.iter().any(|&at| is_other(at));
            found.filter(|types| options.finds_types() && is_free(types))
        });
        let [source, target] = ends.map(|at| given.clone().nth(at).unwrap_or_default());
        let is_asked = [options.source.is_some(), options.target.is_some()];
        let node_types = match &options.node_types {
            Some(of) => Some(types_in_order(of, (ends, [weight, time]), given, is_asked)),
            None => types_by_role([source, target]).filter(|_| !options.one_set),
        };
        Ok(Self {
            ends,
            asked,
            weight,
            time,
            types,
            extra,
            name_direction: say_direction(source, target),
            node_types,
        })
    }

    /// Whether the names or the caller say the two ends.
    pub(super) fn are_said(&self) -> bool {
        self.name_direction || self.asked.iter().all(Option::is_some)
    }

    /// Whether the caller asked for the column `at`, as an end or as what else it holds.
    pub(super) fn asks_for(&self, at: usize) -> bool {
        let asked = [self.asked[0], self.asked[1], self.weight, self.time];
        let is_of_types = self.types.is_some_and(|types| types.contains(&at));
        asked.contains(&Some(at)) || is_of_types || self.extra.contains(&at)
    }

    pub(super) fn is_used(&self, at: usize) -> bool {
        self.ends.contains(&at) || self.asks_for(at)
    }

    /// The columns of each role: the ends, the weight, the time and the types.
    pub(super) fn columns(&self) -> impl PartialEq {
        (self.ends, self.weight, self.time, self.types)
    }

    /// Whether the graph is that of `other`: each column has the same role, and the names say the same
    /// direction and the same types.
    pub(super) fn is_same_as(&self, other: &Self) -> bool {
        self.columns() == other.columns()
            && self.name_direction == other.name_direction
            && self.node_types == other.node_types
    }
}

/// The column that `asked` names, in a text of `columns` columns with these `names`, where it has a
/// header.
fn resolve<'n>(
    asked: &str,
    names: Option<impl Iterator<Item = &'n str> + Clone>,
    columns: usize,
) -> Result<usize, TextError> {
    let given = names.clone().into_iter().flatten();
    column_at(asked, given, columns).map_err(|beyond| match (beyond, names) {
        (Some(position), _) => TextError::BeyondColumns { position, columns },
        (None, Some(names)) => TextError::UnknownColumn(UnknownColumn::of(asked, names)),
        (None, None) => TextError::NoHeader {
            name: asked.to_owned(),
        },
    })
}

/// The columns that `options` ask for, of a line of `columns` fields, before it is known whether
/// the line is a header.
#[derive(Debug)]
pub(super) struct AskedFor<'o> {
    /// The names of those that are asked for by name. A position that the line does not have is a
    /// name.
    pub(super) named: Vec<&'o str>,
    /// The source and the target where there is no header.
    pub(super) ends: [usize; 2],
}

impl<'o> AskedFor<'o> {
    pub(super) fn of(options: &'o TextOptions, columns: usize) -> Self {
        let at = |name: &String| position(name).filter(|&p| p <= columns).map(|p| p - 1);
        let place = |asked: &Option<String>| asked.as_ref().and_then(at);
        let of_others = |column: usize| {
            let types = options.types.iter().flatten();
            let mut others = [&options.weight, &options.time]
                .into_iter()
                .flatten()
                .chain(types);
            others.any(|name| at(name) == Some(column))
        };
        Self {
            named: (columns_of(options).filter(|name| at(name).is_none()))
                .map(String::as_str)
                .collect(),
            ends: source_and_target(
                [place(&options.source), place(&options.target)],
                of_others,
                &[],
                std::iter::empty(),
            ),
        }
    }
}

/// Every column that `options` ask for.
fn columns_of(options: &TextOptions) -> impl Iterator<Item = &String> {
    let one = [
        &options.source,
        &options.target,
        &options.weight,
        &options.time,
    ];
    let types = options.types.iter().flatten();
    (one.into_iter().flatten())
        .chain(types)
        .chain(&options.extra)
}

/// The last of the positions, from 1, that `options` ask for; 0 without one.
pub(super) fn last_position(options: &TextOptions) -> usize {
    let positions = columns_of(options).filter_map(|name| position(name));
    positions.max().unwrap_or_default()
}
