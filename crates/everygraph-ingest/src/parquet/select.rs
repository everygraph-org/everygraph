// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Which columns of a file are the source, the target, the weight and the time, and which one
//! of a table of nodes has their identifiers.

use everygraph_format::columns::MAX_NAME_BYTES;

use super::meta::{Columns, Leaf, Logical, Physical, Unit};
use super::{ParquetError, ParquetOptions, Part, Plan, Role, Time, Value};
use crate::text::{
    Answer, Answers, Call, Claim, ColumnNames, Has, IdType, NameTwice, NoColumn, NoEnd, Open,
    Passed, Question, Reading, SHOWN, TimeUnit, Times, UnknownColumn, answers, check_only,
    column_at, column_named, column_of_nodes, ends_of_types, has_no_name, is_of_no_nodes, only,
    say_direction, source_and_target, types_before, types_by_role, types_in_order,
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
    /// By the name that it has in the first file.
    Named {
        /// The name.
        name: String,
        /// Whether another column of the first file has it in another case, so that only the very name
        /// tells the column.
        is_exact: bool,
    },
    /// By its place in the first file, where it must have the same name.
    At {
        /// The place.
        place: Place,
        /// The name.
        name: String,
        /// [`ParquetError::OtherName::others`].
        others: Vec<usize>,
    },
}

/// A place, from 0.
#[derive(Clone, Copy, Debug)]
pub(super) enum Place {
    /// Among the columns of a file.
    Column(usize),
    /// Among those that the names of its folders give.
    Folder(usize),
}

/// The parameters of a read whose column may be the name of a folder.
const OF_FOLDERS: [&str; 2] = ["weight", "time"];

/// What the columns that are read are asked for by; `None` for one that no one asked for.
#[derive(Clone, Debug, Default)]
pub(super) struct Asked {
    pub(super) source: Option<Ask>,
    pub(super) target: Option<Ask>,
    pub(super) weight: Option<Ask>,
    pub(super) time: Option<Ask>,
    pub(super) types: Option<[Ask; 2]>,
    pub(super) node: Option<Ask>,
    /// The folders whose names give dates, where a value of theirs that stands for none does not
    /// say it.
    pub(super) dates: Vec<String>,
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
            dates: Vec::new(),
        }
    }
}

/// How the files after the first are asked for the column that this one has at `at`, for the
/// parameter `option`: by its name, exactly or else in another case, also where it was asked for by its
/// position, for another file may have its columns in another order. Where the name does not tell the
/// column, being blank or that of two, it is at the same place in each. The columns of this one are
/// `names`, first its own, so many as `columns`.
pub(super) fn again(option: &'static str, at: usize, (names, columns): (&[String], usize)) -> Ask {
    let name = &names[at];
    let may_be = names.iter().take(may_be(option, columns, names.len()));
    let same = may_be
        .clone()
        .enumerate()
        .filter(|(_, other)| *other == name);
    let all = names.iter().map(String::as_str);
    let twice = only(same.map(|(at, _)| at), (name, Some(option)), all).err();
    if twice.is_some() || name.trim().is_empty() {
        let others = twice.map_or_else(Vec::new, |twice| {
            let mut others = twice.positions.clone();
            others.retain(|&other| other != at + 1 && twice.option_at(other).is_some());
            others
        });
        let place = match at.checked_sub(columns) {
            None => Place::Column(at),
            Some(at) => Place::Folder(at),
        };
        Ask::At {
            place,
            name: name.clone(),
            others,
        }
    } else {
        let mut same = may_be.filter(|other| other.eq_ignore_ascii_case(name));
        Ask::Named {
            name: name.clone(),
            is_exact: same.nth(1).is_some(),
        }
    }
}

/// How many of `all` columns, the `own` ones of a file and then its folders, the parameter `option` may
/// be.
fn may_be(option: &str, own: usize, all: usize) -> usize {
    if OF_FOLDERS.contains(&option) {
        all
    } else {
        own
    }
}

/// Whether two of `names` are `name`.
fn is_twice<'n>(names: impl Iterator<Item = &'n str>, name: &str) -> bool {
    names.filter(|&other| other == name).nth(1).is_some()
}

/// What a message calls the column at `at` of `names`: its name, with its position where another
/// has the same one, or its position alone where it has no name, or one longer than the name of a
/// column of a graph.
pub(super) fn called<'n>(names: impl Iterator<Item = &'n str> + Clone, at: usize) -> String {
    let name = names.clone().nth(at).unwrap_or_default();
    if name.trim().is_empty() || name.len() > MAX_NAME_BYTES {
        format!("column {}", at + 1)
    } else if is_twice(names, name) {
        format!("{name} (column {})", at + 1)
    } else {
        name.to_owned()
    }
}

/// A file, of whose columns some are read.
#[derive(Clone, Copy, Debug)]
pub(super) struct Table<'a> {
    pub(super) columns: &'a Columns,
    /// The names of its folders that give a column, and its value.
    pub(super) folders: &'a [(String, String)],
    pub(super) of_nodes: bool,
}

impl<'a> Table<'a> {
    pub(super) fn names(self) -> impl Iterator<Item = &'a str> + Clone {
        self.columns.names.iter().map(String::as_str)
    }

    /// What a message calls the column `at`.
    fn name(self, at: usize) -> String {
        called(self.names(), at)
    }

    /// The refusal of a column at `position`, from 1, that is past the last of `columns`.
    fn beyond(self, position: usize, columns: usize) -> ParquetError {
        ParquetError::BeyondColumns {
            position,
            columns,
            of_nodes: self.of_nodes,
        }
    }

    /// The names among which `name` is looked for, for the parameter `option`. Of one that no folder
    /// gives, a column of the file that has the name is the only one that it may mean.
    fn names_for(self, option: &str, name: &str) -> impl Iterator<Item = &'a str> + Clone {
        let own = self.columns.leaves.len();
        let is_own = !OF_FOLDERS.contains(&option)
            && (self.names().take(own)).any(|other| other.eq_ignore_ascii_case(name));
        self.names().take(if is_own { own } else { usize::MAX })
    }

    /// The refusal of a name that is there `twice`, with the folders that have it.
    fn name_twice(self, mut twice: Box<NameTwice>) -> ParquetError {
        let own = self.columns.leaves.len();
        let folders =
            (twice.positions.iter()).filter_map(|at| self.folders.get(at.checked_sub(own + 1)?));
        twice.folders = folders
            .map(|(name, value)| format!("{name}={value}"))
            .collect();
        ParquetError::NameTwice(twice)
    }

    /// The column that `asked` says, for the parameter `option` of the read.
    fn find(self, option: &'static str, asked: &Ask) -> Result<usize, ParquetError> {
        let (own, all) = (self.columns.leaves.len(), self.columns.names.len());
        match asked {
            Ask::Given(name) => {
                let found = column_at((option, name), self.names_for(option, name), all);
                found.map_err(|none| match none {
                    NoColumn::Unknown => {
                        ParquetError::UnknownColumn(UnknownColumn::of(name, self.names()))
                    }
                    NoColumn::Beyond(position) => self.beyond(position, all),
                    NoColumn::Twice(twice) => self.name_twice(twice),
                })
            }
            Ask::Named { name, is_exact } => {
                let names = self.names().take(may_be(option, own, all));
                let found = column_named((name, None), names.clone());
                let found = found.map_err(|twice| self.name_twice(twice))?;
                let is_it = |&at: &usize| !is_exact || names.clone().nth(at) == Some(name);
                (found.filter(is_it))
                    .ok_or_else(|| ParquetError::NotAsFirst(UnknownColumn::of(name, names)))
            }
            Ask::At {
                place,
                name: first,
                others,
            } => {
                let (at, columns) = match *place {
                    Place::Column(at) => (at, own),
                    Place::Folder(at) => (own + at, all),
                };
                match self.names().take(columns).nth(at) {
                    None => Err(self.beyond(at + 1, columns)),
                    Some(name) if name == first => Ok(at),
                    Some(name) => Err(ParquetError::OtherName {
                        position: at + 1,
                        name: name.to_owned(),
                        first: first.clone(),
                        option,
                        others: others.clone(),
                    }),
                }
            }
        }
    }

    fn leaf(self, at: usize, role: &'static str) -> Result<Leaf, ParquetError> {
        let what = match self.columns.leaves.get(at) {
            None => "the name of a folder",
            Some(Some(leaf)) if !leaf.repeated => return Ok(*leaf),
            Some(Some(_)) => "a list",
            Some(None) => "a nested column",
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

    /// How the time in column `at` is read, in the unit that `options` ask for; `dates` are the
    /// folders of [`Asked::dates`].
    fn time(
        self,
        at: usize,
        options: &ParquetOptions,
        dates: &[String],
    ) -> Result<Value<Time, Times>, ParquetError> {
        let unit = options.time_unit;
        if let Some((name, value)) = at
            .checked_sub(self.columns.leaves.len())
            .map(|at| &self.folders[at])
        {
            let is_missing = options.missing.place(value).is_some();
            let dates = match is_missing {
                true => dates.contains(name),
                false => crate::text::is_date(value.as_bytes()),
            };
            let times = match unit {
                Some(unit) => Times::Since1970(unit),
                None if dates => Times::Dates,
                None => Times::Numbers,
            };
            let is_one = is_missing || crate::text::time_of(value.as_bytes(), times).is_some();
            return (is_one.then_some(Value::Folder(times)))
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
    /// What the identifiers of each of the two `ends` are read as, and its type. They are refused
    /// where a type is of no identifier, and where the two are not of one type and are nodes of
    /// one, and not of `two_types`.
    fn ids(
        self,
        [source, target]: [usize; 2],
        two_types: bool,
    ) -> Result<[(Role, Leaf); 2], ParquetError> {
        let ids = [
            (self.id(source, "a source")?, self.leaf(source, "a source")?),
            (self.id(target, "a target")?, self.leaf(target, "a target")?),
        ];
        let [(of_source, source_leaf), (of_target, target_leaf)] = ids;
        if !two_types && (of_source != of_target || !source_leaf.is_of_type(target_leaf)) {
            let [of_source, of_target] = [source_leaf, target_leaf].map(describe);
            return Err(ParquetError::TwoTypes([
                (self.name(source), of_source),
                (self.name(target), of_target),
            ]));
        }
        Ok(ids)
    }

    /// The two ends, `asked` being those that `options` ask for, where the weight and the time are
    /// the columns `others`, and the types of the nodes are asked for in the columns `of_types`.
    /// The rule is that of a text ([`answers`]). No value is read here, and a type is no form of its
    /// list: no column is passed over, so that a column without a name is an end only where two
    /// columns are all that is left, and the file is refused where one is before an end. Where the
    /// types make a graph of no answer, the ends are those of the first, whose types are then the
    /// refusal: it is what the file is without its columns that have no name.
    fn ends(
        self,
        asked: [Option<usize>; 2],
        (others, of_types): ([Option<usize>; 2], Option<[usize; 2]>),
        options: &ParquetOptions,
    ) -> Result<[usize; 2], ParquetError> {
        let columns = self.columns.leaves.len();
        let names = self.names().take(columns);
        let has_role = |at: usize| {
            others.contains(&Some(at)) || of_types.is_some_and(|types| types.contains(&at))
        };
        let ends = |passed: &[usize]| source_and_target(asked, has_role, passed, names.clone());
        let by_place = ends(&[]).map_err(ParquetError::NameTwice)?;
        let name = |at: usize| names.clone().nth(at).unwrap_or_default();
        let is_said = say_direction(name(by_place[0]), name(by_place[1]))
            || asked.iter().all(Option::is_some);
        if columns < 2 || is_said {
            return Ok(by_place);
        }
        // An end that only its place says may be none, where its name is seldom that of nodes; and it
        // is none where no identifier has its type.
        let has = |at: usize| match self.id(at, "an end") {
            _ if asked.contains(&Some(at)) || has_role(at) => Has::ARole,
            _ if has_no_name(name(at)) => Has::Question(NoEnd::Blank),
            Err(ParquetError::WrongType { of, .. }) => Has::Question(NoEnd::Type(of)),
            _ if is_of_no_nodes(|at| names.clone().nth(at), at) => Has::Question(NoEnd::Name),
            _ => Has::Nodes,
        };
        let passing = |passed: &[usize]| {
            let ends = ends(passed).map_err(drop)?;
            let are_there = ends.iter().all(|&at| at < columns);
            are_there.then_some(ends).ok_or(())
        };
        // Fewer than two columns are left: the refusal of the one that is not there says it.
        let Ok(mut found) = answers(columns, has, Passed::default(), passing, |ends| *ends) else {
            return Ok(by_place);
        };
        let is_graph = |ends: [usize; 2]| self.ids(ends, options.node_types.is_some()).is_ok();
        let no_graph = |found: &Answers<[usize; 2]>| {
            found.too_many.is_none() && !found.tables.iter().any(|one| is_graph(one.table))
        };
        match found.question.clone() {
            // It is one table; or no answer is a graph by its types, and the ends are refused.
            None => Ok(found.tables[0].table),
            Some(_) if no_graph(&found) => {
                Ok(found.tables.first().map_or(by_place, |one| one.table))
            }
            Some((at, sign)) => {
                // A blank name over a column that makes a graph with no other is no question where
                // another column is one.
                found.tables.retain(|one| is_graph(one.table));
                let ends: Vec<usize> = found.tables.iter().flat_map(|one| one.table).collect();
                let is_asked = |at: &usize| !has_no_name(name(*at)) || ends.contains(at);
                for one in &mut found.tables {
                    if one.without.iter().any(is_asked) {
                        one.without.retain(is_asked);
                    }
                }
                let first = &found.tables[0];
                let asks = Some(at).filter(is_asked).or(first.without.first().copied());
                let question = match asks.map(|at| (at, has(at))) {
                    Some((at, Has::Question(sign))) => (at, sign),
                    _ => (at, sign),
                };
                let open = self.open(found, question, others, options);
                Err(ParquetError::Open(Box::new(open)))
            }
        }
    }

    /// The tables that the file may be by the answers `found`, and what the first `question` asks.
    fn open(
        self,
        found: Answers<[usize; 2]>,
        (at, sign): (usize, NoEnd),
        others: [Option<usize>; 2],
        options: &ParquetOptions,
    ) -> Open {
        let fields = self.names().take(self.columns.leaves.len());
        let counted = (found.tables.iter()).flat_map(|one| {
            let said = one.with.iter().chain(&one.without);
            said.chain(&one.table).copied()
        });
        let names = ColumnNames::of_all(fields.clone(), counted.collect());
        let is_asked = [options.source.is_some(), options.target.is_some()];
        let types = |ends: [usize; 2]| {
            let given = options.node_types.as_ref()?;
            let types = types_in_order(given, (ends, others), fields.clone(), is_asked);
            (types != *given).then_some(types)
        };
        let reading = |one: &Answer<[usize; 2]>| Reading {
            call: Call {
                ends: one.table.map(|at| {
                    let name = names.get(at).map(str::to_owned);
                    Some(name.unwrap_or_else(|| (at + 1).to_string()))
                }),
                node_types: types(one.table),
                ..Call::default()
            },
            ends: one.table,
            counts_on: vec![Claim::of_nodes(&one.with, &one.without, |at| {
                has_no_name(self.names().nth(at).unwrap_or_default())
            })],
            leaves_out: None,
            asks_form: false,
        };
        let question = match (found.too_many, sign) {
            (Some(columns), _) => Question::TooMany(columns),
            (None, NoEnd::Blank) => Question::NoName,
            (None, sign) => Question::End {
                column: self.name(at),
                sign,
            },
        };
        let tables = found.tables.len();
        Open {
            question,
            readings: found.tables.iter().take(SHOWN).map(reading).collect(),
            more: tables.saturating_sub(SHOWN),
            edits: Vec::new(),
            names,
            top: None,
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

/// The role of a column of types, in messages.
const TYPE: &str = "a type of node";

/// The columns that are `asked` for in `table`, of edges, read as `options` say, and the fields to
/// read (each a leaf, once).
pub(super) fn edges(
    table: Table<'_>,
    asked: &Asked,
    options: &ParquetOptions,
) -> Result<(Picked, Vec<usize>), ParquetError> {
    let find = |option, asked: &Option<Ask>| {
        let found = asked.as_ref().map(|asked| table.find(option, asked));
        found.transpose()
    };
    let mut ends = [
        find("source", &asked.source)?,
        find("target", &asked.target)?,
    ];
    let weight = find("weight", &asked.weight)?;
    let time = find("time", &asked.time)?;
    let types = asked.types.as_ref().map(|[source, target]| {
        let source = table.find("source_type", source)?;
        Ok::<_, ParquetError>([source, table.find("target_type", target)?])
    });
    let types = types.transpose()?;
    let of_fields = table.columns.leaves.len();
    if let Some(names) = options.node_types.as_ref().filter(|_| ends == [None; 2])
        && let Some(named) = ends_of_types(
            names,
            |at| {
                [weight, time].contains(&Some(at)) || types.is_some_and(|types| types.contains(&at))
            },
            table.names().take(of_fields),
        )
        .map_err(ParquetError::NameTwice)?
    {
        ends = named.map(Some);
    }
    if ends == [None; 2]
        && let Some(column) = column_of_nodes(table.names().take(of_fields))
    {
        return Err(ParquetError::OfNodes(column.to_owned()));
    }
    let [source, target] = table.ends(ends, ([weight, time], types), options)?;
    if let Some(at) = [source, target]
        .into_iter()
        .find(|at| *at >= of_fields && !ends.contains(&Some(*at)))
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
        let is_asked = options.node_types.is_some() || options.one_set;
        found.filter(|types| !is_asked && types.iter().all(is_free))
    });
    for at in types.into_iter().flatten() {
        if table.id(at, TYPE)? != Role::Bytes {
            return Err(table.wrong(at, table.leaf(at, TYPE)?, TYPE));
        }
    }
    // The identifiers of two types of node are each of their own type, but where the rows give
    // the types, and each column has identifiers of every one.
    let has_types = types.is_none()
        && (options.node_types.is_some()
            || !options.one_set
                && types_by_role([&table.name(source), &table.name(target)]).is_some());
    let ids = table.ids([source, target], has_types)?;
    for (at, (role, leaf)) in [source, target].into_iter().zip(ids) {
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
                let is_one = options.missing.place(value).is_some()
                    || crate::text::weight_of(value.as_bytes()).is_some();
                return (is_one.then_some(Value::Folder(())))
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
        .map(|at| table.time(at, options, &asked.dates))
        .transpose()?;

    let mut read: Vec<usize> = Vec::new();
    let mut slot = |field: usize| {
        read.iter().position(|&r| r == field).unwrap_or_else(|| {
            read.push(field);
            read.len() - 1
        })
    };
    let plan = Plan {
        roles: ids.map(|(role, _)| role),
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
/// one named for them, or `:ID`, else the first. A name of two columns is refused.
pub(super) fn nodes(
    table: Table<'_>,
    asked: Option<&Ask>,
) -> Result<(Picked, Vec<usize>), ParquetError> {
    const ID: &str = "node_id";
    // The name of a folder is no identifier.
    let names = || table.names().take(table.columns.leaves.len());
    let named = |name: &&str| names().position(|n| n.eq_ignore_ascii_case(name));
    let of_role = || column_of_nodes(names()).as_ref().and_then(named);
    let found = IDENTIFIERS.iter().find_map(named).or_else(of_role);
    let at = match (asked, found) {
        (Some(asked), _) => table.find(ID, asked)?,
        (None, Some(at)) => {
            let only = check_only((at, ID), names().enumerate(), names());
            only.map_err(ParquetError::NameTwice)?;
            at
        }
        (None, None) => 0,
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
