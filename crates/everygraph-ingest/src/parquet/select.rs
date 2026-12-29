// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Which columns of a file are the source, the target, the weight and the time, and which one
//! of a table of nodes has their identifiers.

use super::meta::{Field, Leaf, Logical, Physical, Unit};
use super::{ParquetError, ParquetOptions, Part, Plan, Role, Time, Value};
use crate::text::{
    IdType, Nameless, Reading, TimeUnit, Times, column_at, column_of_nodes, ends_of_types,
    has_no_name, source_and_target, types_before, types_by_role,
};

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
    pub(super) types: Option<[usize; 2]>,
}

/// How a column is asked for.
#[derive(Clone, Debug)]
pub(super) enum Ask {
    /// As a user does: by its name in any case, or by its position from 1.
    Given(String),
    /// By the very name that it has in the first file.
    Named(String),
    /// By its position, from 0.
    At(usize),
}

/// What the columns that are read are asked for by; `None` for one that no one asked for.
#[derive(Clone, Debug, Default)]
pub(super) struct Asked {
    pub(super) source: Option<Ask>,
    pub(super) target: Option<Ask>,
    pub(super) weight: Option<Ask>,
    pub(super) time: Option<Ask>,
    pub(super) types: Option<[Ask; 2]>,
    pub(super) node: Option<Ask>,
}

impl Asked {
    /// What `options` ask for.
    pub(super) fn of(options: &ParquetOptions) -> Self {
        let given = |asked: &Option<String>| asked.clone().map(Ask::Given);
        Self {
            source: given(&options.source),
            target: given(&options.target),
            weight: given(&options.weight),
            time: given(&options.time),
            types: options.types.clone().map(|types| types.map(Ask::Given)),
            node: given(&options.node_id),
        }
    }
}

/// How the files after the first are asked for the column that this one, whose columns are
/// `names`, has at `at`, where it was `asked` for: by its position where that was what was asked,
/// else by its name, which a file with two columns of it does not settle.
pub(super) fn again(asked: Option<&String>, at: usize, names: &[String]) -> Ask {
    let name = &names[at];
    let by_position = asked.is_some_and(|asked| !name.eq_ignore_ascii_case(asked));
    if by_position {
        Ask::At(at)
    } else {
        Ask::Named(name.clone())
    }
}

/// Whether two of `names` are `name`.
fn is_twice<'n>(names: impl Iterator<Item = &'n str>, name: &str) -> bool {
    names.filter(|&other| other == name).nth(1).is_some()
}

/// What a message calls the column at `at` of `names`: its name, with its position where another
/// has the same one, or its position alone where it has no name.
pub(super) fn called<'n>(names: impl Iterator<Item = &'n str> + Clone, at: usize) -> String {
    let name = names.clone().nth(at).unwrap_or_default();
    if name.trim().is_empty() {
        format!("column {}", at + 1)
    } else if is_twice(names, name) {
        format!("{name} (column {})", at + 1)
    } else {
        name.to_owned()
    }
}

/// The columns of a file: those at the top of its schema, then those that the names of its
/// folders give (`day=2024-03-01`).
#[derive(Clone, Copy, Debug)]
pub(super) struct Table<'a> {
    pub(super) fields: &'a [Field],
    pub(super) folders: &'a [(String, String)],
    pub(super) of_nodes: bool,
}

impl<'a> Table<'a> {
    pub(super) fn names(self) -> impl Iterator<Item = &'a str> + Clone {
        let fields = self.fields.iter().map(|field| field.name.as_str());
        fields.chain(self.folders.iter().map(|(name, _)| name.as_str()))
    }

    /// What a message calls the column `at`.
    fn name(self, at: usize) -> String {
        called(self.names(), at)
    }

    /// The refusal of a column at `position`, from 1, that is past the last.
    fn beyond(self, position: usize) -> ParquetError {
        ParquetError::BeyondColumns {
            position,
            columns: self.fields.len() + self.folders.len(),
            of_nodes: self.of_nodes,
        }
    }

    fn find(self, asked: &Ask) -> Result<usize, ParquetError> {
        let columns = self.fields.len() + self.folders.len();
        let (name, found) = match asked {
            Ask::Given(name) => (name, column_at(name, self.names(), columns)),
            Ask::Named(name) => {
                let found = self.names().position(|other| other == name);
                (name, found.ok_or(None))
            }
            &Ask::At(at) if at < columns => return Ok(at),
            &Ask::At(at) => {
                return Err(self.beyond(at + 1));
            }
        };
        let at = found.map_err(|position| match position {
            Some(position) => self.beyond(position),
            None => ParquetError::UnknownColumn {
                name: name.clone(),
                columns: self.names().map(str::to_owned).collect(),
            },
        })?;
        // The columns that the name may mean: none, where it is a position.
        let exact = self.names().any(|other| other == name);
        let is_named = |other: &str| match exact {
            true => other == name,
            false => other.eq_ignore_ascii_case(name),
        };
        let named = (1..).zip(self.names()).filter(|(_, other)| is_named(other));
        let positions: Vec<usize> = named.map(|(position, _)| position).take(3).collect();
        if positions.len() > 1 {
            return Err(ParquetError::NameTwice {
                name: name.clone(),
                positions,
            });
        }
        Ok(at)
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

impl Table<'_> {
    /// The two ends, `asked` being those asked for, where the weight and the time are the columns
    /// `others`. No value is read here: that a column without a name has the numbers of the rows is
    /// known by the types alone, where it has integers and only the columns after it are alike.
    fn ends(
        self,
        asked: [Option<usize>; 2],
        others: [Option<usize>; 2],
    ) -> Result<[usize; 2], ParquetError> {
        let columns = self.fields.len();
        let names = self.names().take(columns);
        let find = |passed: &[usize]| {
            source_and_target(
                asked,
                |at| others.contains(&Some(at)),
                passed,
                names.clone(),
            )
        };
        let leaf = |at: usize| self.leaf(at, "a source").ok().filter(|_| at < columns);
        let are_alike = |[source, target]: [usize; 2]| {
            let role = |at: usize| self.id(at, "a source").ok().filter(|_| at < columns);
            role(source).is_some_and(|of| role(target) == Some(of))
                && (leaf(source).zip(leaf(target))).is_some_and(|(a, b)| a.is_of_type(b))
        };
        let mut passed = Vec::new();
        let mut ends = find(&passed);
        for (at, name) in names.clone().enumerate().filter(|_| columns > 1) {
            let may_name_rows = name.trim().is_empty() || leaf(at).is_some_and(integer);
            if !has_no_name(name) || !may_name_rows {
                break;
            }
            if !ends.contains(&at) || asked.contains(&Some(at)) {
                continue;
            }
            passed.push(at);
            let after = find(&passed);
            if !are_alike(after) || are_alike(ends) {
                let readings = [(Nameless::Rows, after), (Nameless::End(at), ends)];
                let are_there =
                    |(_, ends): &(Nameless, [usize; 2])| ends.iter().all(|&at| at < columns);
                let reading = |(nameless, [source, target]): (_, [usize; 2])| Reading {
                    nameless,
                    source,
                    target,
                    weight: others[0],
                    time: others[1],
                    directed: None,
                };
                let readings = readings.into_iter().filter(are_there).map(reading);
                return Err(ParquetError::Nameless(readings.collect()));
            }
            ends = after;
        }
        Ok(ends)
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

/// The role of a column of types, in messages.
const TYPE: &str = "a type of node";

/// The columns that are `asked` for in `table`, of edges, read as `options` say, and the fields to
/// read (each a leaf, once).
pub(super) fn edges(
    table: Table<'_>,
    asked: &Asked,
    options: &ParquetOptions,
) -> Result<(Picked, Vec<usize>), ParquetError> {
    let find = |asked: &Option<Ask>| asked.as_ref().map(|asked| table.find(asked)).transpose();
    let weight = find(&asked.weight)?;
    let time = find(&asked.time)?;
    let types = asked.types.as_ref();
    let types = types
        .map(|[source, target]| Ok::<_, ParquetError>([table.find(source)?, table.find(target)?]));
    let types = types.transpose()?;
    let of_fields = table.fields.len();
    let mut asked = [find(&asked.source)?, find(&asked.target)?];
    if let Some(names) = options.node_types.as_ref().filter(|_| asked == [None; 2])
        && let Some(ends) = ends_of_types(
            names,
            |at| {
                [weight, time].contains(&Some(at)) || types.is_some_and(|types| types.contains(&at))
            },
            table.names().take(of_fields),
        )
    {
        asked = ends.map(Some);
    }
    if asked == [None; 2]
        && let Some(column) = column_of_nodes(table.names().take(of_fields))
    {
        return Err(ParquetError::OfNodes(column.to_owned()));
    }
    let [source, target] = table.ends(asked, [weight, time])?;
    if let Some(at) = [source, target]
        .into_iter()
        .find(|at| *at >= of_fields && !asked.contains(&Some(*at)))
    {
        return Err(match of_fields {
            0 | 1 => ParquetError::BeyondColumns {
                position: at + 1,
                columns: of_fields,
                of_nodes: false,
            },
            columns => ParquetError::NoColumnLeft(columns),
        });
    }
    if source == target {
        return Err(ParquetError::SameColumn(table.name(source)));
    }
    let types = types.or_else(|| {
        let found = types_before([source, target], table.names().take(of_fields));
        let is_free = |at: &usize| ![weight, time].contains(&Some(*at));
        found.filter(|types| options.node_types.is_none() && types.iter().all(is_free))
    });
    for at in types.into_iter().flatten() {
        if table.id(at, TYPE)? != Role::Bytes {
            return Err(table.wrong(at, table.leaf(at, TYPE)?, TYPE));
        }
    }
    let roles = [table.id(source, "a source")?, table.id(target, "a target")?];
    let leaves = [
        table.leaf(source, "a source")?,
        table.leaf(target, "a target")?,
    ];
    // The identifiers of two types of node are each of their own type, but where the rows give
    // the types, and each column has identifiers of every one.
    let is_one_type = roles[0] == roles[1] && leaves[0].is_of_type(leaves[1]);
    let has_types = types.is_none()
        && (options.node_types.is_some()
            || types_by_role([&table.name(source), &table.name(target)]).is_some());
    if !has_types && !is_one_type {
        let [of_source, of_target] = leaves.map(describe);
        return Err(ParquetError::TwoTypes([
            (table.name(source), of_source),
            (table.name(target), of_target),
        ]));
    }
    for ((at, role), leaf) in [source, target].into_iter().zip(roles).zip(leaves) {
        if ![IdType::Auto, role.ids()].contains(&options.ids) {
            return Err(ParquetError::IdsOfType {
                column: table.name(at),
                of: describe(leaf),
            });
        }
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
        roles,
        source: slot(source),
        target: slot(target),
        weight: weighted.map(|value| value.at(&mut slot)),
        time: timed.map(|value| value.at(&mut slot)),
        types: types.map(|types| types.map(&mut slot)),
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
        types,
    };
    Ok((picked, read))
}

/// The names, in any case, of the column of a table of nodes that has their identifiers, the
/// first of them that there is.
const IDENTIFIERS: [&str; 2] = ["id", "node"];

/// The column of `table`, of nodes, that has their identifiers: the one `asked` for, else the
/// one named for them, or `:ID`, else the first.
pub(super) fn nodes(
    table: Table<'_>,
    asked: Option<&Ask>,
) -> Result<(Picked, Vec<usize>), ParquetError> {
    let named = |name: &&str| table.names().position(|n| n.eq_ignore_ascii_case(name));
    let of_role = || column_of_nodes(table.names()).as_ref().and_then(named);
    let at = match asked {
        Some(asked) => table.find(asked)?,
        None => (IDENTIFIERS.iter().find_map(named))
            .or_else(of_role)
            .unwrap_or(0),
    };
    let role = table.id(at, "the identifier of a node")?;
    let picked = Picked {
        plan: Plan {
            roles: [role; 2],
            source: 0,
            target: 0,
            weight: None,
            time: None,
            types: None,
        },
        source: at,
        target: at,
        weight: None,
        time: None,
        times: None,
        types: None,
    };
    Ok((picked, vec![at]))
}

/// What the weight of a part and its time are, in messages: the type of each column, or how the
/// name of the folder is read; `None` for what is not there.
pub(super) fn described(part: &Part) -> [Option<String>; 2] {
    let typed = |slot: usize| describe(part.slots[slot].leaf);
    [
        part.plan.weight.map(|weight| match weight {
            Value::Column(slot, ()) => typed(slot),
            Value::Folder(()) => "a number in the name of a folder".to_owned(),
        }),
        part.plan.time.map(|time| match time {
            Value::Column(slot, _) => typed(slot),
            Value::Folder(Times::Dates) => "a date in the name of a folder".to_owned(),
            Value::Folder(_) => "a number in the name of a folder".to_owned(),
        }),
    ]
}

/// A column's type in messages: its physical type and what its logical type says.
pub(super) fn describe(leaf: Leaf) -> String {
    let logical = match leaf.logical {
        Logical::Plain => "",
        Logical::Unsigned => " (unsigned)",
        Logical::String => " (string)",
        Logical::Timestamp(Unit::Millis) => " (timestamp in ms)",
        Logical::Timestamp(Unit::Micros) => " (timestamp in us)",
        Logical::Timestamp(Unit::Nanos) => " (timestamp in ns)",
        Logical::Date => " (date)",
        Logical::Uuid => " (UUID)",
        Logical::Bytes | Logical::Other => " (with a logical type)",
    };
    format!("{}{logical}", leaf.physical.name())
}
