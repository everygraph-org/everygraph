// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A table written to a file, as `--out` and Python's `Table.write` write it: the
//! identifiers of the nodes in place of their numbers in the graph ([`Nodes`]), a batch of
//! rows at a time ([`write_rows`]), as `PATH.partial` renamed into place once it is durable
//! (`docs/ux-contract.md` C-1).
//!
//! In a graph with types of node, a column `X` of nodes is two columns of a table: the type
//! `X_type` ([`of_type`]), then the identifier. Every table gets both from [`Nodes`].

use std::cell::OnceCell;
use std::fs::File;
use std::path::{Path, PathBuf};

use everygraph_core::{Budget, ByteSource, Memory, MemoryKind, NodeArray, NodeId};
use everygraph_engine::planner::Refusal;
use everygraph_engine::run::{self, Validity};
use everygraph_format::columns::TimeUnit;
use everygraph_format::container::{Container, Provenance};
use everygraph_ingest::ids::{
    Dictionary, DictionaryError, IdColumnType, KeyKind, Named, OwnedKey, shown,
};
use everygraph_io::table::{
    self, FileSize, Format, TableError, TableWriter, TimeForm, Type, Values,
};
use everygraph_kernels::result::{ColumnSpec, Domain, EdgeNames, ResultColumnType, is_valid};
use serde_json::Value;

use crate::opening::AHEAD;

/// Rows per batch.
pub const BATCH: usize = 1 << 14;
/// The sign bit, which the dictionary flips in a signed key (`KeyKind::Integers`).
const SIGN: u64 = 1 << 63;

/// How identifiers are written: as the integers they are, or as text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Unsigned,
    Signed,
    Text,
}

/// How a column of nodes is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Form {
    /// The identifiers of every type.
    kind: Kind,
    /// The bytes of the longest name of a type of node; `None` in a graph without.
    type_name: Option<usize>,
}

impl Form {
    /// That of sets of identifiers whose keys are `keys`, read from columns of these types, with
    /// the names of their types where they have one.
    fn of<'n>(
        sets: impl Iterator<Item = (KeyKind, IdColumnType)>,
        names: impl Iterator<Item = &'n str>,
    ) -> Self {
        let kinds = sets.map(|(keys, column)| match (keys, column) {
            (KeyKind::Integers, IdColumnType::Int { .. }) => Kind::Signed,
            (KeyKind::Integers, _) => Kind::Unsigned,
            _ => Kind::Text,
        });
        let of_both = |one, other| if one == other { one } else { Kind::Text };
        Self {
            kind: kinds.reduce(of_both).unwrap_or(Kind::Text),
            type_name: names.map(str::len).max(),
        }
    }

    fn columns(self, name: &str, nullable: bool) -> Vec<(String, Type)> {
        let keys = match self.kind {
            Kind::Unsigned => Type::U64(nullable),
            Kind::Signed => Type::I64(nullable),
            Kind::Text => Type::Text(nullable),
        };
        let types = self
            .type_name
            .map(|_| (of_type(name), Type::Text(nullable)));
        types.into_iter().chain([(name.to_owned(), keys)]).collect()
    }
}

/// The name of the column of the types of the nodes of the column `name`.
#[must_use]
pub fn of_type(name: &str) -> String {
    format!("{name}_type")
}

/// A batch of a column of nodes: their identifiers, and before them the type of each in a graph
/// with types of node.
#[derive(Debug)]
pub struct Ids {
    types: Option<Vec<Option<String>>>,
    keys: Keys,
}

impl Ids {
    /// The values of each of its columns in a file.
    pub fn values(&self) -> impl Iterator<Item = Values<'_>> {
        let types = self.types.iter().map(|types| Values::Text(types));
        types.chain([self.keys.values()])
    }

    /// Row `j` of each of its columns, as text; empty for none.
    pub fn text(&self, j: usize) -> impl Iterator<Item = String> {
        let types = self.types.iter();
        types
            .map(move |types| types[j].clone().unwrap_or_default())
            .chain([self.keys.text(j)])
    }

    /// Row `j` of each of its columns, as a pipe gets it ([`escaped`]); empty for none.
    pub fn piped(&self, j: usize) -> impl Iterator<Item = String> {
        let types = self.types.iter();
        types
            .map(move |types| escaped(types[j].as_deref().unwrap_or_default().as_bytes()))
            .chain([self.keys.piped(j)])
    }

    /// Row `j` of each of its columns, as JSON: a number for integers.
    pub fn json(&self, j: usize) -> impl Iterator<Item = Value> {
        let types = self.types.iter();
        types
            .map(move |types| types[j].clone().map_or(Value::Null, Value::from))
            .chain([self.keys.json(j)])
    }
}

/// A batch of identifiers; `None` where there is no node.
#[derive(Debug)]
enum Keys {
    /// Integers from 0.
    Unsigned(Vec<Option<u64>>),
    /// Integers, some of them negative.
    Signed(Vec<Option<i64>>),
    /// Identifiers of any other kind, as text; and in the order of their rows, the bytes of those
    /// that are not UTF-8.
    Text(Vec<Option<String>>, Vec<(usize, Vec<u8>)>),
}

impl Keys {
    fn values(&self) -> Values<'_> {
        match self {
            Self::Unsigned(v) => Values::U64(v),
            Self::Signed(v) => Values::I64(v),
            Self::Text(v, _) => Values::Text(v),
        }
    }

    fn text(&self, j: usize) -> String {
        match self {
            Self::Unsigned(v) => v[j].map_or_else(String::new, |x| x.to_string()),
            Self::Signed(v) => v[j].map_or_else(String::new, |x| x.to_string()),
            Self::Text(v, _) => v[j].clone().unwrap_or_default(),
        }
    }

    fn piped(&self, j: usize) -> String {
        match self {
            Self::Text(v, bytes) => match bytes.binary_search_by_key(&j, |(row, _)| *row) {
                Ok(at) => escaped(&bytes[at].1),
                Err(_) => escaped(v[j].as_deref().unwrap_or_default().as_bytes()),
            },
            _ => self.text(j),
        }
    }

    fn json(&self, j: usize) -> Value {
        match self {
            Self::Unsigned(v) => v[j].map_or(Value::Null, Value::from),
            Self::Signed(v) => v[j].map_or(Value::Null, Value::from),
            Self::Text(v, _) => v[j].clone().map_or(Value::Null, Value::from),
        }
    }
}

/// `text` as a pipe gets it (`docs/api-sketch.md` § 5.3): a tab, a line end and a backslash are
/// written `\t`, `\n`, `\r` and `\\`, as PostgreSQL's text `COPY` does, and a byte that is not UTF-8
/// `\xff`. A value that a reader of tables would change, which starts or ends with a blank or starts
/// with a quote, is in quotes.
#[must_use]
pub fn escaped(text: &[u8]) -> String {
    let quoted = text.starts_with(b" ") || text.starts_with(b"\"") || text.ends_with(b" ");
    let quote = if quoted { "\"" } else { "" };
    let mut out = String::with_capacity(text.len() + 2);
    out.push_str(quote);
    for chunk in text.utf8_chunks() {
        for c in chunk.valid().chars() {
            match c {
                '\t' => out.push_str("\\t"),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\\' => out.push_str("\\\\"),
                '"' if quoted => out.push_str("\"\""),
                c => out.push(c),
            }
        }
        out.extend(chunk.invalid().iter().map(|byte| format!("\\x{byte:02x}")));
    }
    out.push_str(quote);
    out
}

/// How the identifiers of a graph are written: what sizes the rows that hold them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IdForm {
    written: Form,
    /// The bytes that the longest one takes as text, or the longest name of a type of node, as
    /// [`Nodes::ids`] holds them; 0 for integers without types, held as numbers.
    pub longest: usize,
    /// The characters of an average one as text, rounded up; of integers, the most of a sample.
    pub average: u64,
}

/// How many times the average identifier the longest one is taken for, before any is read: of the
/// graphs of names that were measured, 4.3 times in DBLP and 9.7 in the titles of Wikipedia
/// (`dblp-author-paper`, `wiki-clickstream`). One of 64 KiB is not foreseen, so a refusal that this
/// decides says that the run may need more ([`IdForm::ahead`]).
const LONGEST: u64 = 10;

impl IdForm {
    /// About the form of those of the graph of `file`, before any of them is read; `None` where it
    /// has no dictionary, or more types than what is held before the plan has room for: a
    /// thousand, with the longest names.
    pub fn about<S: ByteSource>(file: &Container<S>) -> Option<Self> {
        let ahead = Budget::new(AHEAD);
        let types = Dictionary::types_of(&ahead, |name| file.find(name)).ok()?;
        let nodes: u64 = types.iter().map(|of| u64::from(of.nodes)).sum();
        let bytes: u64 = (types.iter())
            .map(|of| u64::from(of.nodes) * of.form.average)
            .sum();
        let average = bytes.div_ceil(nodes.max(1));
        let written = Form::of(
            types.iter().map(|of| (of.form.kind, of.form.column)),
            types.iter().filter_map(|of| of.name.as_deref()),
        );
        let longest = match written.kind {
            Kind::Text => usize::try_from(LONGEST * average).ok()?,
            Kind::Unsigned | Kind::Signed => 0,
        };
        (!types.is_empty()).then(|| Self {
            written,
            longest: longest.max(written.type_name.unwrap_or(0)),
            average,
        })
    }

    /// `refused`, the refusal of work on identifiers of [`about`](Self::about) this form: where they
    /// are text, its budgets are the least that it needs.
    #[must_use]
    pub fn ahead(&self, refused: Refusal) -> Refusal {
        match self.written.kind {
            Kind::Text => refused.at_least(),
            Kind::Unsigned | Kind::Signed => refused,
        }
    }

    /// The columns of a table that the column `name` of nodes is, with their types in a file.
    #[must_use]
    pub fn columns(&self, name: &str, nullable: bool) -> Vec<(String, Type)> {
        self.written.columns(name, nullable)
    }

    /// The columns of a table that the result column `spec` is, with their types in a file.
    #[must_use]
    pub fn columns_of(&self, spec: &ColumnSpec) -> Vec<(String, Type)> {
        let nullable = spec.nullable;
        let ty = match spec.ty {
            ResultColumnType::Node => return self.columns(spec.name, nullable),
            ResultColumnType::U32 => Type::U32(nullable),
            ResultColumnType::U64 => Type::U64(nullable),
            ResultColumnType::I64 => Type::I64(nullable),
            ResultColumnType::F32 => Type::F32(nullable),
            ResultColumnType::F64 => Type::F64(nullable),
            ResultColumnType::Bool => Type::Bool(nullable),
        };
        vec![(spec.name.to_owned(), ty)]
    }

    /// The characters of a value of the columns of nodes: those of an average identifier, and no
    /// fewer than the longest name of a type.
    #[must_use]
    pub fn characters(&self) -> u64 {
        self.average.max(self.written.type_name.unwrap_or(0) as u64)
    }

    /// Bytes [`Nodes::ids`] holds for `rows` rows at most.
    #[must_use]
    pub fn ids_bytes(&self, rows: usize) -> u64 {
        let text = size_of::<Option<String>>() + self.longest;
        let row = match self.written.kind {
            Kind::Text => text,
            Kind::Unsigned | Kind::Signed => size_of::<Option<u64>>(),
        };
        let of_type = self.written.type_name.map_or(0, |_| text);
        rows as u64 * (size_of::<Option<u32>>() + row + of_type) as u64
    }
}

/// The identifiers of a graph's nodes.
#[derive(Debug)]
pub struct Nodes<'a, S> {
    dictionary: Dictionary<'a, S>,
    written: Form,
    form: OnceCell<IdForm>,
}

impl<'a, S: ByteSource> Nodes<'a, S> {
    /// Those of `dictionary`.
    #[must_use]
    pub fn new(dictionary: Dictionary<'a, S>) -> Self {
        let sets = dictionary.sets().iter().map(Named::set);
        let written = Form::of(
            sets.map(|set| (set.kind(), set.column())),
            dictionary.types(),
        );
        Self {
            written,
            dictionary,
            form: OnceCell::new(),
        }
    }

    /// The first of the names that are not UTF-8, and how many there are: no table that leaves as data
    /// holds them, for its text is in UTF-8 and two of them could be written as one. Every name is
    /// read, unless the `record` of the build counts none.
    ///
    /// # Errors
    ///
    /// A key could not be read.
    pub fn not_utf8(&self, record: &Provenance) -> Result<Option<(Vec<u8>, u64)>, DictionaryError> {
        let counted = record.parameters.get("counts.not_utf8");
        if counted.is_some_and(|count| count == "0") {
            return Ok(None);
        }
        self.names_that(|name| std::str::from_utf8(name).is_err())
    }

    /// The first of the names that are such as `is` says, and how many there are. Every name is
    /// read, but for those of the kinds that are written in digits and letters.
    ///
    /// # Errors
    ///
    /// A key could not be read.
    pub fn names_that(
        &self,
        is: impl Fn(&[u8]) -> bool,
    ) -> Result<Option<(Vec<u8>, u64)>, DictionaryError> {
        let (mut name, mut found) = (Vec::new(), None);
        let of_text = (self.dictionary.sets().iter().map(Named::set)).filter(|set| {
            set.column() == IdColumnType::Utf8
                && matches!(set.kind(), KeyKind::Bytes | KeyKind::Fixed { .. })
        });
        for (set, id) in of_text.flat_map(|set| (0..set.len()).map(move |id| (set, id))) {
            set.normalized_key(NodeId::new(id), &mut name)?;
            if is(&name) {
                found.get_or_insert_with(|| (name.clone(), 0)).1 += 1;
            }
        }
        Ok(found)
    }

    /// The dictionary of the identifiers.
    #[must_use]
    pub const fn dictionary(&self) -> &Dictionary<'a, S> {
        &self.dictionary
    }

    /// The columns of a table that the column `name` of nodes is, with their types in a file.
    #[must_use]
    pub fn columns(&self, name: &str, nullable: bool) -> Vec<(String, Type)> {
        self.written.columns(name, nullable)
    }

    /// The form of the identifiers. Every key that is text is read, once.
    ///
    /// # Errors
    ///
    /// A key could not be read.
    pub fn form(&self) -> Result<IdForm, DictionaryError> {
        if let Some(&form) = self.form.get() {
            return Ok(form);
        }
        let nodes = self.dictionary.len();
        let step = match self.written.kind {
            Kind::Text => 1,
            Kind::Unsigned | Kind::Signed => (nodes as usize).div_ceil(1000).max(1),
        };
        self.form_of((0..nodes).step_by(step))
    }

    /// The form of the identifiers of the nodes `ids`, each read once. Where it was not asked for
    /// before, it is what [`form`](Self::form) says from now on: for the few rows of a query, which
    /// reads no identifier that it does not show.
    ///
    /// # Errors
    ///
    /// A key could not be read.
    pub fn form_of(&self, ids: impl Iterator<Item = u32>) -> Result<IdForm, DictionaryError> {
        let (mut longest, mut most, mut total, mut read) = (0, 0, 0, 0_u64);
        for id in ids {
            let (text, bytes) = self.text(id)?;
            longest = longest.max(text.capacity() + bytes.map_or(0, |bytes| bytes.capacity()));
            most = most.max(text.len() as u64);
            total += text.len() as u64;
            read += 1;
        }
        let (longest, average) = match self.written.kind {
            Kind::Text => (longest, total.div_ceil(read.max(1))),
            Kind::Unsigned | Kind::Signed => (0, most),
        };
        Ok(*self.form.get_or_init(|| IdForm {
            written: self.written,
            longest: longest.max(self.written.type_name.unwrap_or(0)),
            average,
        }))
    }

    /// The identifier of `id`, as text; and its bytes, where it is not UTF-8.
    fn text(&self, id: u32) -> Result<(String, Option<Vec<u8>>), DictionaryError> {
        Ok(match self.dictionary.key(NodeId::new(id))? {
            OwnedKey::Text(text) => (text, None),
            OwnedKey::NotUtf8(bytes) => (shown(&bytes).into_owned(), Some(bytes)),
            key => (key.to_string(), None),
        })
    }

    /// The identifiers of `ids`, in vectors of the length `ids` says it has.
    ///
    /// # Errors
    ///
    /// As [`form`](Self::form).
    pub fn ids(&self, ids: impl Iterator<Item = Option<u32>>) -> Result<Ids, DictionaryError> {
        let mut buf = Vec::new();
        let ids: Vec<Option<u32>> = ids.collect();
        let types = self.written.type_name.map(|_| {
            each(&ids, |id| {
                let name = self.dictionary.type_of(NodeId::new(id))?;
                Ok(name.unwrap_or_default().to_owned())
            })
        });
        let mut integer = |id: u32| -> Result<u64, DictionaryError> {
            buf.clear();
            self.dictionary.normalized_key(NodeId::new(id), &mut buf)?;
            let bytes: [u8; 8] = buf
                .as_slice()
                .try_into()
                .map_err(|_| DictionaryError::Corrupt("an integer key that is not 8 bytes"))?;
            Ok(u64::from_be_bytes(bytes))
        };
        let keys = match self.written.kind {
            Kind::Unsigned => Keys::Unsigned(each(&ids, &mut integer)?),
            Kind::Signed => Keys::Signed(each(&ids, |id| Ok((integer(id)? ^ SIGN).cast_signed()))?),
            Kind::Text => {
                let (mut names, mut not_utf8) = (Vec::with_capacity(ids.len()), Vec::new());
                for (row, &id) in ids.iter().enumerate() {
                    let (name, bytes) = id.map(|id| self.text(id)).transpose()?.unzip();
                    names.push(name);
                    not_utf8.extend(bytes.flatten().map(|bytes| (row, bytes)));
                }
                Keys::Text(names, not_utf8)
            }
        };
        Ok(Ids {
            types: types.transpose()?,
            keys,
        })
    }
}

/// `f` of each id of `ids`, `None` where there is none.
fn each<T>(
    ids: &[Option<u32>],
    mut f: impl FnMut(u32) -> Result<T, DictionaryError>,
) -> Result<Vec<Option<T>>, DictionaryError> {
    ids.iter().map(|id| id.map(&mut f).transpose()).collect()
}

/// A value of each row of a column, by the row's number; `None` is a null.
pub type Read<'a, T> = Box<dyn Fn(usize) -> Option<T> + Send + Sync + 'a>;

/// The values of a column.
#[expect(missing_debug_implementations, reason = "functions")]
pub enum Cells<'a> {
    /// Nodes, by their numbers in the graph: [`Nodes::columns`] in the file.
    Node(Read<'a, u32>),
    /// Unsigned 32-bit integers.
    U32(Read<'a, u32>),
    /// Unsigned 64-bit integers.
    U64(Read<'a, u64>),
    /// Signed 64-bit integers.
    I64(Read<'a, i64>),
    /// binary32.
    F32(Read<'a, f32>),
    /// binary64.
    F64(Read<'a, f64>),
    /// `true` or `false`.
    Bool(Read<'a, bool>),
    /// Times.
    Time(TimeForm, Read<'a, i64>),
}

impl Cells<'_> {
    /// The columns of a file that they are, with their types: as the column `name`, which holds
    /// nulls or not, of a table of `nodes`.
    fn columns<S: ByteSource>(
        &self,
        (name, nullable): (&str, bool),
        nodes: &Nodes<'_, S>,
    ) -> Vec<(String, Type)> {
        let ty = match self {
            Self::Node(_) => return nodes.columns(name, nullable),
            Self::U32(_) => Type::U32(nullable),
            Self::U64(_) => Type::U64(nullable),
            Self::I64(_) => Type::I64(nullable),
            Self::F32(_) => Type::F32(nullable),
            Self::F64(_) => Type::F64(nullable),
            Self::Bool(_) => Type::Bool(nullable),
            Self::Time(form, _) => Type::Time(*form, nullable),
        };
        vec![(name.to_owned(), ty)]
    }
}

/// A column to write: its name, whether it holds nulls, and its values.
pub type Column<'a> = (&'a str, bool, Cells<'a>);

/// How the times `values` of a column in `unit` are written, `None` where it has none.
pub fn time_form(unit: TimeUnit, values: impl IntoIterator<Item = Option<i64>>) -> TimeForm {
    let unit = match unit {
        TimeUnit::Second => table::TimeUnit::Second,
        TimeUnit::Millisecond => table::TimeUnit::Millisecond,
        TimeUnit::Microsecond => table::TimeUnit::Microsecond,
        TimeUnit::Nanosecond => table::TimeUnit::Nanosecond,
    };
    TimeForm::of(unit, values.into_iter().flatten())
}

/// The columns of the result `table` of a graph whose edges have these `names`: of one of a row
/// for each node, `node` before its own.
#[must_use]
pub fn of_result<'a>(table: &'a run::Table, names: &'a EdgeNames) -> Vec<Column<'a>> {
    fn read<'a, T: Copy + Send + Sync>(
        values: &'a NodeArray<T>,
        valid: Option<&'a Validity>,
    ) -> Read<'a, T> {
        Box::new(move |i| is_valid(valid, i).then(|| values[i]))
    }
    let each = (table.schema().domain == Domain::Nodes)
        .then(|| Cells::Node(Box::new(|i| u32::try_from(i).ok())))
        .map(|cells| ("node", false, cells));
    let own = table.columns().map(|(spec, column, valid)| {
        let cells = match column {
            run::Column::Node(v) => Cells::Node(read(v, valid)),
            run::Column::U32(v) => Cells::U32(read(v, valid)),
            run::Column::U64(v) => Cells::U64(read(v, valid)),
            run::Column::I64(v) => match names.unit(spec) {
                Some(unit) => {
                    let read = read(v, valid);
                    Cells::Time(time_form(unit, (0..v.len()).map(&read)), read)
                }
                None => Cells::I64(read(v, valid)),
            },
            run::Column::F32(v) => Cells::F32(read(v, valid)),
            run::Column::F64(v) => Cells::F64(read(v, valid)),
            run::Column::Bool(v) => Cells::Bool(read(v, valid)),
        };
        (names.name(table.schema(), spec), spec.nullable, cells)
    });
    each.into_iter().chain(own).collect()
}

/// Why a table was not written.
#[derive(Debug)]
pub enum WriteError {
    /// The budget has no room for a batch, or the file could not be written.
    Table(TableError),
    /// An identifier could not be read.
    Ids(DictionaryError),
    /// The caller stopped it.
    Stopped,
}

impl From<TableError> for WriteError {
    fn from(e: TableError) -> Self {
        Self::Table(e)
    }
}

impl From<DictionaryError> for WriteError {
    fn from(e: DictionaryError) -> Self {
        Self::Ids(e)
    }
}

/// What [`write_rows`] holds beside `nodes`, at the most: a batch of rows, and what its file is
/// written from.
///
/// # Errors
///
/// As [`Nodes::form`].
pub fn written_from<S: ByteSource>(
    format: Format,
    nodes: &Nodes<'_, S>,
    (columns, rows): (&[Column<'_>], usize),
) -> Result<[(&'static str, u64); 2], DictionaryError> {
    let most = rows.min(BATCH);
    let (mut batch, mut longest) = (0, 0);
    for (_, _, cells) in columns {
        batch += match cells {
            Cells::Node(_) => {
                let ids = nodes.form()?;
                longest = ids.longest;
                ids.ids_bytes(most)
            }
            _ => (most * size_of::<Option<u64>>()) as u64,
        };
    }
    let of_column = |(name, nullable, cells): &Column<'_>| cells.columns((name, *nullable), nodes);
    let types: Vec<Type> = (columns.iter().flat_map(of_column))
        .map(|(_, ty)| ty)
        .collect();
    let file = format.bound(&types, rows as u64, BATCH, longest);
    Ok([("batch of rows", batch), ("buffers of the file", file)])
}

/// The least and the most bytes that a file of `format` takes with `rows` rows, before any value is
/// known ([`Format::file_bytes`]). `columns` gives each column as what it is in the
/// file, and the characters of a value of it as text.
pub fn file_bytes(
    format: Format,
    columns: impl Iterator<Item = (Vec<(String, Type)>, u64)>,
    rows: u64,
) -> FileSize {
    let columns: Vec<_> = columns
        .flat_map(|(columns, characters)| {
            (columns.into_iter()).map(move |(name, ty)| (name, ty, characters))
        })
        .collect();
    format.file_bytes(&columns, rows, BATCH as u64)
}

/// The most bytes of the file of what [`write_rows`] writes, where that is text by the digits of
/// the integers that it has: they are read once.
///
/// # Errors
///
/// As [`Nodes::form`].
pub fn most_bytes<S: ByteSource>(
    format: Format,
    nodes: &Nodes<'_, S>,
    (columns, rows): (&[Column<'_>], usize),
) -> Result<u64, DictionaryError> {
    fn digits(values: impl Iterator<Item = u64>) -> u64 {
        values
            .max()
            .map_or(0, |most| u64::from(most.max(1).ilog10()) + 1)
    }
    let as_text = matches!(format, Format::Csv | Format::Json);
    let columns = (columns.iter())
        .map(|(name, nullable, cells)| {
            let characters = match cells {
                Cells::Node(_) => nodes.form()?.characters(),
                _ if !as_text => 0,
                Cells::U32(read) => digits((0..rows).filter_map(read).map(u64::from)),
                Cells::U64(read) => digits((0..rows).filter_map(read)),
                // With its sign.
                Cells::I64(read) => 1 + digits((0..rows).filter_map(read).map(i64::unsigned_abs)),
                // The format knows how long these are.
                Cells::F32(_) | Cells::F64(_) | Cells::Bool(_) | Cells::Time(..) => 0,
            };
            Ok((cells.columns((name, *nullable), nodes), characters))
        })
        .collect::<Result<Vec<_>, DictionaryError>>()?;
    let (_, most) = file_bytes(format, columns.into_iter(), rows as u64);
    Ok(most)
}

/// The key of what a file says of its result: that of its schema in Arrow (`docs/api-sketch.md`
/// § 3.4).
pub const META: &str = "everygraph";

/// What a file of a result of `operation` says of it: how it was `truncated`, if it was. Nothing
/// that changes from one run to the next, so the same result is the same file.
#[must_use]
pub fn meta(operation: &str, truncated: Option<Value>) -> String {
    serde_json::json!({"operation": operation, "truncated": truncated}).to_string()
}

/// Writes `columns`, of `rows` rows, to `path` in `format`, with the identifiers of `nodes`,
/// a batch at a time, each held in `memory`, and its [`meta`] under [`META`]. `written` hears of
/// the rows of each batch, and stops the writing with `false`. Returns the bytes of the file.
///
/// # Errors
///
/// [`WriteError`]; there is then no file at `path` that was not there before.
pub fn write_rows<S: ByteSource>(
    (path, format, meta): (&Path, Format, &str),
    nodes: &Nodes<'_, S>,
    memory: &Memory,
    (columns, rows): (&[Column<'_>], usize),
    mut written: impl FnMut(u64) -> bool,
) -> Result<u64, WriteError> {
    let of_column = |(name, nullable, cells): &Column<'_>| cells.columns((name, *nullable), nodes);
    let schema: Vec<_> = columns.iter().flat_map(of_column).collect();
    let [(_, bytes), _] = written_from(format, nodes, (columns, rows))?;
    let _batch = memory
        .reserve("a batch of rows", MemoryKind::Anonymous, bytes)
        .map_err(TableError::Memory)?;
    write(
        (path, format, &[(META, meta)]),
        (memory, &WriteError::Table),
        &schema,
        |writer| {
            for start in (0..rows).step_by(BATCH) {
                let range = start..rows.min(start + BATCH);
                let batch = (columns.iter())
                    .map(|(_, _, cells)| Batch::of(cells, range.clone(), nodes))
                    .collect::<Result<Vec<_>, _>>()?;
                let values: Vec<Values<'_>> = batch.iter().flat_map(Batch::values).collect();
                writer.write(&values)?;
                if !written(range.len() as u64) {
                    return Err(WriteError::Stopped);
                }
            }
            Ok(())
        },
    )
}

/// Writes a table of columns `schema` to `path` in `format`, with what is `said` of it
/// ([`TableWriter::create`]), its writer held in `memory`:
/// `fill` writes its batches. Returns the bytes of the file.
///
/// # Errors
///
/// `failed`, of why the file could not be written, or that the budget has no room for its
/// buffer; what `fill` returns. There is then no file at `path` that was not there before.
pub fn write<E>(
    (path, format, said): (&Path, Format, &[(&str, &str)]),
    (memory, failed): (&Memory, &dyn Fn(TableError) -> E),
    schema: &[(String, Type)],
    fill: impl FnOnce(&mut TableWriter) -> Result<(), E>,
) -> Result<u64, E> {
    let partial = everygraph_io::partial(path);
    let io = |e| failed(TableError::Io(e));
    let file = File::create(&partial).map_err(io)?;
    let mut guard = Partial(Some(partial.clone()));
    let mut writer = TableWriter::create(file, format, schema, said, memory).map_err(failed)?;
    fill(&mut writer)?;
    let bytes = writer.finish().map_err(io)?;
    everygraph_io::persist(&partial, path).map_err(io)?;
    guard.0 = None;
    Ok(bytes)
}

/// The values of a column in one batch.
enum Batch {
    Ids(Ids),
    U32(Vec<Option<u32>>),
    U64(Vec<Option<u64>>),
    I64(Vec<Option<i64>>),
    F32(Vec<Option<f32>>),
    F64(Vec<Option<f64>>),
    Bool(Vec<Option<bool>>),
    Time(TimeForm, Vec<Option<i64>>),
}

impl Batch {
    /// The values of the rows `range` of `cells`.
    fn of<S: ByteSource>(
        cells: &Cells<'_>,
        range: std::ops::Range<usize>,
        nodes: &Nodes<'_, S>,
    ) -> Result<Self, DictionaryError> {
        Ok(match cells {
            Cells::Node(read) => Self::Ids(nodes.ids(range.map(read))?),
            Cells::U32(read) => Self::U32(range.map(read).collect()),
            Cells::U64(read) => Self::U64(range.map(read).collect()),
            Cells::I64(read) => Self::I64(range.map(read).collect()),
            Cells::F32(read) => Self::F32(range.map(read).collect()),
            Cells::F64(read) => Self::F64(range.map(read).collect()),
            Cells::Bool(read) => Self::Bool(range.map(read).collect()),
            Cells::Time(form, read) => Self::Time(*form, range.map(read).collect()),
        })
    }

    fn values(&self) -> Vec<Values<'_>> {
        vec![match self {
            Self::Ids(v) => return v.values().collect(),
            Self::U32(v) => Values::U32(v),
            Self::U64(v) => Values::U64(v),
            Self::I64(v) => Values::I64(v),
            Self::F32(v) => Values::F32(v),
            Self::F64(v) => Values::F64(v),
            Self::Bool(v) => Values::Bool(v),
            Self::Time(form, v) => Values::Time(*form, v),
        }]
    }
}

/// Removes the `.partial` file it holds, unless it was renamed into place and taken out.
#[derive(Debug)]
pub struct Partial(pub Option<PathBuf>);

impl Drop for Partial {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}
