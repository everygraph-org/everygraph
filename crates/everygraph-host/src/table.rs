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

use everygraph_core::{ByteSource, Memory, MemoryKind, NodeArray, NodeId};
use everygraph_engine::run::{self, Validity};
use everygraph_ingest::ids::{Dictionary, DictionaryError, IdColumnType, KeyKind};
use everygraph_io::table::{Format, TableError, TableWriter, Type, Values};
use everygraph_kernels::result::{ColumnSpec, Domain, ResultColumnType, is_valid};
use serde_json::Value;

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
    /// Identifiers of any other kind, as text.
    Text(Vec<Option<String>>),
}

impl Keys {
    fn values(&self) -> Values<'_> {
        match self {
            Self::Unsigned(v) => Values::U64(v),
            Self::Signed(v) => Values::I64(v),
            Self::Text(v) => Values::Text(v),
        }
    }

    fn text(&self, j: usize) -> String {
        match self {
            Self::Unsigned(v) => v[j].map_or_else(String::new, |x| x.to_string()),
            Self::Signed(v) => v[j].map_or_else(String::new, |x| x.to_string()),
            Self::Text(v) => v[j].clone().unwrap_or_default(),
        }
    }

    fn json(&self, j: usize) -> Value {
        match self {
            Self::Unsigned(v) => v[j].map_or(Value::Null, Value::from),
            Self::Signed(v) => v[j].map_or(Value::Null, Value::from),
            Self::Text(v) => v[j].clone().map_or(Value::Null, Value::from),
        }
    }
}

/// The identifiers of a graph's nodes.
#[derive(Debug)]
pub struct Nodes<'a, S> {
    dictionary: Dictionary<'a, S>,
    /// How the identifiers of every type are written.
    kind: Kind,
    /// The bytes of the longest identifier as text, and of an average one, rounded up;
    /// for integers, held as numbers, 0 and the longest of a sample.
    text: OnceCell<(usize, u64)>,
    /// The bytes of the longest name of a type of node; `None` in a graph without.
    type_name: Option<usize>,
}

impl<'a, S: ByteSource> Nodes<'a, S> {
    /// Those of `dictionary`.
    #[must_use]
    pub fn new(dictionary: Dictionary<'a, S>) -> Self {
        let kinds = dictionary
            .sets()
            .iter()
            .map(|of| match (of.set().kind(), of.set().column()) {
                (KeyKind::Integers, IdColumnType::Int { .. }) => Kind::Signed,
                (KeyKind::Integers, _) => Kind::Unsigned,
                _ => Kind::Text,
            });
        let of_both = |one, other| if one == other { one } else { Kind::Text };
        Self {
            kind: kinds.reduce(of_both).unwrap_or(Kind::Text),
            text: OnceCell::new(),
            type_name: dictionary.types().map(str::len).max(),
            dictionary,
        }
    }

    /// The dictionary of the identifiers.
    #[must_use]
    pub const fn dictionary(&self) -> &Dictionary<'a, S> {
        &self.dictionary
    }

    /// The columns of a table that the column `name` of nodes is, with their types in a file.
    #[must_use]
    pub fn columns(&self, name: &str, nullable: bool) -> Vec<(String, Type)> {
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

    /// The most bytes that a value of a column of nodes takes as text: the longest identifier,
    /// 0 for integers, held as numbers, or the longest name of a type. Every key is read, once.
    ///
    /// # Errors
    ///
    /// A key could not be read.
    pub fn longest(&self) -> Result<usize, DictionaryError> {
        Ok(self.sizes()?.0.max(self.type_name.unwrap_or(0)))
    }

    /// The bytes of the longest name of a type of node; 0 in a graph without.
    #[must_use]
    pub fn type_name(&self) -> u64 {
        self.type_name.unwrap_or(0) as u64
    }

    /// The characters of an average identifier as text, rounded up; of integers, the most of
    /// a sample.
    ///
    /// # Errors
    ///
    /// As [`longest`](Self::longest).
    pub fn average(&self) -> Result<u64, DictionaryError> {
        Ok(self.sizes()?.1)
    }

    fn sizes(&self) -> Result<(usize, u64), DictionaryError> {
        if let Some(&sizes) = self.text.get() {
            return Ok(sizes);
        }
        let nodes = self.dictionary.len();
        let (mut longest, mut average) = (0, 0);
        if self.kind == Kind::Text {
            let mut total = 0;
            for id in 0..nodes {
                let text = self.text(id)?;
                longest = longest.max(text.capacity());
                total += text.len() as u64;
            }
            average = total.div_ceil(u64::from(nodes).max(1));
        } else {
            for id in (0..nodes).step_by((nodes as usize).div_ceil(1000).max(1)) {
                average = average.max(self.text(id)?.len() as u64);
            }
        }
        Ok(*self.text.get_or_init(|| (longest, average)))
    }

    /// The identifier of `id`, as text.
    fn text(&self, id: u32) -> Result<String, DictionaryError> {
        Ok(self.dictionary.key(NodeId::new(id))?.to_string())
    }

    /// The identifiers of `ids`, in vectors of the length `ids` says it has.
    ///
    /// # Errors
    ///
    /// As [`longest`](Self::longest).
    pub fn ids(&self, ids: impl Iterator<Item = Option<u32>>) -> Result<Ids, DictionaryError> {
        let mut buf = Vec::new();
        let ids: Vec<Option<u32>> = ids.collect();
        let types = self.type_name.map(|_| {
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
        let keys = match self.kind {
            Kind::Unsigned => Keys::Unsigned(each(&ids, &mut integer)?),
            Kind::Signed => Keys::Signed(each(&ids, |id| Ok((integer(id)? ^ SIGN).cast_signed()))?),
            Kind::Text => Keys::Text(each(&ids, |id| self.text(id))?),
        };
        Ok(Ids {
            types: types.transpose()?,
            keys,
        })
    }

    /// Bytes [`ids`](Self::ids) holds for `rows` rows at most.
    ///
    /// # Errors
    ///
    /// As [`longest`](Self::longest).
    pub fn ids_bytes(&self, rows: usize) -> Result<u64, DictionaryError> {
        let row = match self.kind {
            Kind::Text => size_of::<Option<String>>() + self.sizes()?.0,
            Kind::Unsigned | Kind::Signed => size_of::<Option<u64>>(),
        };
        let of_type = self
            .type_name
            .map_or(0, |len| size_of::<Option<String>>() + len);
        Ok(rows as u64 * (size_of::<Option<u32>>() + row + of_type) as u64)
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
        };
        vec![(name.to_owned(), ty)]
    }
}

/// A column to write: its name, whether it holds nulls, and its values.
pub type Column<'a> = (&'a str, bool, Cells<'a>);

/// The columns of the result `table`: of one of a row for each node, `node` before its own.
#[must_use]
pub fn of_result(table: &run::Table) -> Vec<Column<'_>> {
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
            run::Column::I64(v) => Cells::I64(read(v, valid)),
            run::Column::F32(v) => Cells::F32(read(v, valid)),
            run::Column::F64(v) => Cells::F64(read(v, valid)),
            run::Column::Bool(v) => Cells::Bool(read(v, valid)),
        };
        (spec.name, spec.nullable, cells)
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

/// Writes `columns`, of `rows` rows, to `path` in `format`, with the identifiers of `nodes`,
/// a batch at a time, each held in `memory`. `written` hears of the rows of each batch, and
/// stops the writing with `false`. Returns the bytes of the file.
///
/// # Errors
///
/// [`WriteError`]; there is then no file at `path` that was not there before.
pub fn write_rows<S: ByteSource>(
    (path, format): (&Path, Format),
    nodes: &Nodes<'_, S>,
    memory: &Memory,
    (columns, rows): (&[Column<'_>], usize),
    mut written: impl FnMut(u64) -> bool,
) -> Result<u64, WriteError> {
    let of_column = |(name, nullable, cells): &Column<'_>| cells.columns((name, *nullable), nodes);
    let schema: Vec<_> = columns.iter().flat_map(of_column).collect();
    let most = rows.min(BATCH);
    let mut bytes = 0;
    for (_, _, cells) in columns {
        bytes += match cells {
            Cells::Node(_) => nodes.ids_bytes(most)?,
            _ => (most * size_of::<Option<u64>>()) as u64,
        };
    }
    let _batch = memory
        .reserve("a batch of rows", MemoryKind::Anonymous, bytes)
        .map_err(TableError::Memory)?;
    write(
        (path, format),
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

/// Writes a table of columns `schema` to `path` in `format`, its writer held in `memory`:
/// `fill` writes its batches. Returns the bytes of the file.
///
/// # Errors
///
/// `failed`, of why the file could not be written, or that the budget has no room for its
/// buffer; what `fill` returns. There is then no file at `path` that was not there before.
pub fn write<E>(
    (path, format): (&Path, Format),
    (memory, failed): (&Memory, &dyn Fn(TableError) -> E),
    schema: &[(String, Type)],
    fill: impl FnOnce(&mut TableWriter) -> Result<(), E>,
) -> Result<u64, E> {
    let partial = everygraph_io::partial(path);
    let io = |e| failed(TableError::Io(e));
    let file = File::create(&partial).map_err(io)?;
    let mut guard = Partial(Some(partial.clone()));
    let mut writer = TableWriter::create(file, format, schema, memory).map_err(failed)?;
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
