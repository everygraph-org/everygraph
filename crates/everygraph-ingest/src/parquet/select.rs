// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Which columns of a file are the source, the target, the weight and the time, and which one
//! of a table of nodes has their identifiers.

use super::meta::{Field, Leaf, Logical, Physical, Unit};
use super::{ParquetError, ParquetOptions, Plan, Role, Time, Value};
use crate::text::{IdType, TimeUnit, Times, column_at, source_and_target};

/// What was picked in the columns of a file: how they are read, and where each one is among
/// them.
#[derive(Clone, Debug)]
pub(super) struct Picked {
    pub(super) plan: Plan,
    pub(super) source: usize,
    pub(super) target: usize,
    pub(super) weight: Option<usize>,
    pub(super) time: Option<usize>,
    pub(super) times: Option<Times>,
    pub(super) ids: IdType,
}

/// The columns of a file: those at the top of its schema, then those that the names of its
/// folders give (`day=2024-03-01`).
#[derive(Clone, Copy, Debug)]
pub(super) struct Table<'a> {
    pub(super) fields: &'a [Field],
    pub(super) folders: &'a [(String, String)],
    /// Whether a column is asked for by the very name that it has, as in the files after the
    /// first.
    pub(super) exact: bool,
}

impl<'a> Table<'a> {
    pub(super) fn names(self) -> impl Iterator<Item = &'a str> + Clone {
        let fields = self.fields.iter().map(|field| field.name.as_str());
        fields.chain(self.folders.iter().map(|(name, _)| name.as_str()))
    }

    /// The name of the column `at`.
    fn name(self, at: usize) -> String {
        self.names().nth(at).unwrap_or_default().to_owned()
    }

    fn find(self, asked: &str) -> Result<usize, ParquetError> {
        let columns = self.fields.len() + self.folders.len();
        let found = if self.exact {
            self.names().position(|name| name == asked).ok_or(None)
        } else {
            column_at(asked, self.names(), columns)
        };
        found.map_err(|position| match position {
            Some(position) => ParquetError::BeyondColumns { position, columns },
            None => ParquetError::UnknownColumn {
                name: asked.to_owned(),
                columns: self.names().map(str::to_owned).collect(),
            },
        })
    }

    fn leaf(self, at: usize, role: &'static str) -> Result<Leaf, ParquetError> {
        let what = match self.fields.get(at) {
            None => "the name of a folder",
            Some(Field {
                leaf: Some(leaf), ..
            }) if !leaf.repeated => return Ok(*leaf),
            Some(Field { leaf: Some(_), .. }) => "a list",
            Some(_) => "a nested column",
        };
        Err(ParquetError::WrongType {
            column: self.name(at),
            of: what.to_owned(),
            role,
        })
    }

    fn wrong(self, at: usize, leaf: Leaf, role: &'static str) -> ParquetError {
        ParquetError::WrongType {
            column: self.name(at),
            of: describe(leaf),
            role,
        }
    }

    /// How an identifier is read. It is compared by its integer or its bytes: a column whose
    /// equal values may differ in their bytes, or that holds numbers, is refused
    /// (`docs/spec/graph-semantics.md` § 2.6).
    fn id(self, at: usize, role: &'static str) -> Result<Role, ParquetError> {
        let leaf = self.leaf(at, role)?;
        let bytes = matches!(leaf.physical, Physical::ByteArray | Physical::Fixed(_));
        if integer(leaf) && leaf.logical == Logical::Unsigned {
            Ok(Role::Unsigned)
        } else if integer(leaf) {
            Ok(Role::Signed)
        } else if bytes && leaf.logical != Logical::Other {
            Ok(Role::Bytes)
        } else {
            Err(self.wrong(at, leaf, role))
        }
    }

    /// How the time in column `at` is read, in the unit asked for.
    fn time(self, at: usize, unit: Option<TimeUnit>) -> Result<Value<Time, Times>, ParquetError> {
        if let Some((name, value)) = at
            .checked_sub(self.fields.len())
            .map(|at| &self.folders[at])
        {
            let dates = crate::text::is_date(value.as_bytes());
            let times = match unit {
                Some(unit) => Times::Since1970(unit),
                None if dates => Times::Dates,
                None => Times::Numbers,
            };
            return (crate::text::time_of(value.as_bytes(), times))
                .map(|_| Value::Folder(times))
                .ok_or_else(|| folder(name, value, "time"));
        }
        let role = "a time";
        let leaf = self.leaf(at, role)?;
        let time = match (leaf.physical, leaf.logical) {
            (Physical::Int64, Logical::Timestamp(unit)) => Time::Timestamp(unit),
            (Physical::Int32, Logical::Date) => Time::Date,
            (Physical::Int96, Logical::Plain) => Time::Int96,
            (Physical::Float | Physical::Double, _) => {
                return unit.map_or(Err(ParquetError::FractionOfTime(self.name(at))), |unit| {
                    Ok(Value::Column(at, Time::Since1970(unit)))
                });
            }
            _ if integer(leaf) => {
                let time = unit.map_or(Time::Numbers, Time::Since1970);
                return Ok(Value::Column(at, time));
            }
            _ => return Err(self.wrong(at, leaf, role)),
        };
        match unit {
            Some(_) => Err(ParquetError::UnitOfDates(self.name(at))),
            None => Ok(Value::Column(at, time)),
        }
    }
}

/// The refusal of the folder `name=value` in the role `role`.
pub(super) fn folder(name: &str, value: &str, role: &'static str) -> ParquetError {
    ParquetError::Folder {
        folder: format!("{name}={value}"),
        role,
    }
}

fn integer(leaf: Leaf) -> bool {
    matches!(leaf.physical, Physical::Int32 | Physical::Int64)
        && matches!(leaf.logical, Logical::Plain | Logical::Unsigned)
}

/// The columns that `options` ask for in `table`, of edges, and the fields to read (each a
/// leaf, once).
pub(super) fn edges(
    table: Table<'_>,
    options: &ParquetOptions,
) -> Result<(Picked, Vec<usize>), ParquetError> {
    let find = |asked: &Option<String>| asked.as_ref().map(|name| table.find(name)).transpose();
    let asked = [find(&options.source)?, find(&options.target)?];
    let weight = find(&options.weight)?;
    let time = find(&options.time)?;
    let of_fields = table.fields.len();
    let has_other_role = |at| [weight, time].contains(&Some(at));
    let [source, target] = source_and_target(asked, has_other_role, table.names().take(of_fields));
    if let Some(at) = [source, target]
        .into_iter()
        .find(|at| *at >= of_fields && !asked.contains(&Some(*at)))
    {
        return Err(match of_fields {
            0 | 1 => ParquetError::BeyondColumns {
                position: at + 1,
                columns: of_fields,
            },
            columns => ParquetError::NoColumnLeft(columns),
        });
    }
    if source == target {
        return Err(ParquetError::SameColumn(table.name(source)));
    }
    let role = table.id(source, "a source")?;
    if role != table.id(target, "a target")? {
        let typed =
            |at, role| Ok::<_, ParquetError>((table.name(at), describe(table.leaf(at, role)?)));
        return Err(ParquetError::TwoTypes([
            typed(source, "a source")?,
            typed(target, "a target")?,
        ]));
    }
    if ![IdType::Auto, role.ids()].contains(&options.ids) {
        return Err(ParquetError::IdsOfType {
            column: table.name(source),
            of: describe(table.leaf(source, "a source")?),
        });
    }
    let weighted = weight
        .map(|at| {
            if let Some((name, value)) = at.checked_sub(of_fields).map(|at| &table.folders[at]) {
                return (crate::text::weight_of(value.as_bytes()))
                    .map(|_| Value::Folder(()))
                    .ok_or_else(|| folder(name, value, "weight"));
            }
            let leaf = table.leaf(at, "a weight")?;
            if integer(leaf) || matches!(leaf.physical, Physical::Float | Physical::Double) {
                Ok(Value::Column(at, ()))
            } else {
                Err(table.wrong(at, leaf, "a weight"))
            }
        })
        .transpose()?;
    let timed = time
        .map(|at| table.time(at, options.time_unit))
        .transpose()?;

    let mut read: Vec<usize> = Vec::new();
    let mut slot = |field: usize| {
        read.iter().position(|&r| r == field).unwrap_or_else(|| {
            read.push(field);
            read.len() - 1
        })
    };
    let plan = Plan {
        role,
        source: slot(source),
        target: slot(target),
        weight: weighted.map(|value| value.at(&mut slot)),
        time: timed.map(|value| value.at(&mut slot)),
    };
    let picked = Picked {
        plan,
        source,
        target,
        weight,
        time,
        times: plan.time.map(|value| match value {
            Value::Folder(times) => times,
            Value::Column(_, Time::Numbers) => Times::Numbers,
            Value::Column(_, Time::Since1970(unit)) => Times::Since1970(unit),
            // Kept as they are.
            Value::Column(_, Time::Timestamp(Unit::Nanos)) => {
                Times::Since1970(TimeUnit::Nanoseconds)
            }
            Value::Column(_, Time::Timestamp(_) | Time::Date | Time::Int96) => Times::Dates,
        }),
        ids: role.ids(),
    };
    Ok((picked, read))
}

/// The names, in any case, of the column of a table of nodes that has their identifiers, the
/// first of them that there is.
const IDENTIFIERS: [&str; 2] = ["id", "node"];

/// The column of `table`, of nodes, that has their identifiers: the one `asked` for, else the
/// one named for them, else the first.
pub(super) fn nodes(
    table: Table<'_>,
    asked: Option<&String>,
) -> Result<(Picked, Vec<usize>), ParquetError> {
    let named = |name: &&str| table.names().position(|n| n.eq_ignore_ascii_case(name));
    let at = match asked {
        Some(asked) => table.find(asked)?,
        None => IDENTIFIERS.iter().find_map(named).unwrap_or(0),
    };
    let role = table.id(at, "the identifier of a node")?;
    let picked = Picked {
        plan: Plan {
            role,
            source: 0,
            target: 0,
            weight: None,
            time: None,
        },
        source: at,
        target: at,
        weight: None,
        time: None,
        times: None,
        ids: role.ids(),
    };
    Ok((picked, vec![at]))
}

/// A column's type in messages: its physical type and what its logical type says.
pub(super) fn describe(leaf: Leaf) -> String {
    let logical = match leaf.logical {
        Logical::Plain => "",
        Logical::Unsigned => " (unsigned)",
        Logical::String => " (string)",
        Logical::Timestamp(_) => " (timestamp)",
        Logical::Date => " (date)",
        Logical::Bytes | Logical::Other => " (with a logical type)",
    };
    format!("{}{logical}", leaf.physical.name())
}
