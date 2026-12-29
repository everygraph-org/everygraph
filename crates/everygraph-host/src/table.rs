// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A table written to a file, as `--out` and Python's `Table.write` write it: the
//! identifiers of the nodes in place of their numbers in the graph ([`Nodes`]), a batch of
//! rows at a time ([`write_rows`]), as `PATH.partial` renamed into place once it is durable
//! (`docs/ux-contract.md` C-1).

use std::cell::OnceCell;
use std::fs::File;
use std::path::{Path, PathBuf};

use everygraph_core::{ByteSource, Memory, MemoryKind, NodeArray, NodeId};
use everygraph_engine::planner::Refusal;
use everygraph_engine::run::{self, Validity};
use everygraph_format::container::Container;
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

impl Kind {
    /// That of the identifiers whose keys are `keys`, read from a column of type `column`.
    const fn of(keys: KeyKind, column: IdColumnType) -> Self {
        match (keys, column) {
            (KeyKind::Integers, IdColumnType::Int { .. }) => Self::Signed,
            (KeyKind::Integers, _) => Self::Unsigned,
            _ => Self::Text,
        }
    }

    const fn file_type(self, nullable: bool) -> Type {
        match self {
            Self::Unsigned => Type::U64(nullable),
            Self::Signed => Type::I64(nullable),
            Self::Text => Type::Text(nullable),
        }
    }

    const fn column_type(self, spec: &ColumnSpec) -> Type {
        let nullable = spec.nullable;
        match spec.ty {
            ResultColumnType::Node => self.file_type(nullable),
            ResultColumnType::U32 => Type::U32(nullable),
            ResultColumnType::U64 => Type::U64(nullable),
            ResultColumnType::I64 => Type::I64(nullable),
            ResultColumnType::F32 => Type::F32(nullable),
            ResultColumnType::F64 => Type::F64(nullable),
            ResultColumnType::Bool => Type::Bool(nullable),
        }
    }
}

/// A batch of identifiers; `None` where there is no node.
#[derive(Debug)]
pub enum Ids {
    /// Integers from 0.
    Unsigned(Vec<Option<u64>>),
    /// Integers, some of them negative.
    Signed(Vec<Option<i64>>),
    /// Identifiers of any other kind, as text.
    Text(Vec<Option<String>>),
}

impl Ids {
    /// The identifiers as the values of a file's column.
    #[must_use]
    pub fn values(&self) -> Values<'_> {
        match self {
            Self::Unsigned(v) => Values::U64(v),
            Self::Signed(v) => Values::I64(v),
            Self::Text(v) => Values::Text(v),
        }
    }

    /// Identifier `j`, as text; empty for none.
    #[must_use]
    pub fn text(&self, j: usize) -> String {
        match self {
            Self::Unsigned(v) => v[j].map_or_else(String::new, |x| x.to_string()),
            Self::Signed(v) => v[j].map_or_else(String::new, |x| x.to_string()),
            Self::Text(v) => v[j].clone().unwrap_or_default(),
        }
    }

    /// Identifier `j`, as JSON: a number for integers.
    #[must_use]
    pub fn json(&self, j: usize) -> Value {
        match self {
            Self::Unsigned(v) => v[j].map_or(Value::Null, Value::from),
            Self::Signed(v) => v[j].map_or(Value::Null, Value::from),
            Self::Text(v) => v[j].clone().map_or(Value::Null, Value::from),
        }
    }
}

/// How the identifiers of a graph are written: what sizes the rows that hold them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IdForm {
    kind: Kind,
    /// The bytes that the longest one takes as text, as [`Nodes::ids`] holds it; 0 for integers,
    /// held as numbers.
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
    /// has no dictionary.
    pub fn about<S: ByteSource>(file: &Container<S>) -> Option<Self> {
        let keys = Dictionary::form_of(|name| file.find(name)).ok()??;
        let kind = Kind::of(keys.kind, keys.column);
        let longest = match kind {
            Kind::Text => usize::try_from(LONGEST * keys.average).ok()?,
            Kind::Unsigned | Kind::Signed => 0,
        };
        Some(Self {
            kind,
            longest,
            average: keys.average,
        })
    }

    /// `refused`, the refusal of work on identifiers of [`about`](Self::about) this form: where they
    /// are text, its budgets are the least that it needs.
    #[must_use]
    pub fn ahead(&self, refused: Refusal) -> Refusal {
        match self.kind {
            Kind::Text => refused.at_least(),
            Kind::Unsigned | Kind::Signed => refused,
        }
    }

    /// The file type of a column of identifiers.
    #[must_use]
    pub fn file_type(&self, nullable: bool) -> Type {
        self.kind.file_type(nullable)
    }

    /// The file type of the result column `spec`.
    #[must_use]
    pub fn column_type(&self, spec: &ColumnSpec) -> Type {
        self.kind.column_type(spec)
    }

    /// Bytes [`Nodes::ids`] holds for `rows` rows at most.
    #[must_use]
    pub fn ids_bytes(&self, rows: usize) -> u64 {
        let row = match self.kind {
            Kind::Text => size_of::<Option<String>>() + self.longest,
            Kind::Unsigned | Kind::Signed => size_of::<Option<u64>>(),
        };
        rows as u64 * row as u64
    }
}

/// The identifiers of a graph's nodes.
#[derive(Debug)]
pub struct Nodes<'a, S> {
    dictionary: Dictionary<'a, S>,
    kind: Kind,
    form: OnceCell<IdForm>,
}

impl<'a, S: ByteSource> Nodes<'a, S> {
    /// Those of `dictionary`.
    #[must_use]
    pub fn new(dictionary: Dictionary<'a, S>) -> Self {
        Self {
            kind: Kind::of(dictionary.kind(), dictionary.column()),
            dictionary,
            form: OnceCell::new(),
        }
    }

    /// The dictionary of the identifiers.
    #[must_use]
    pub const fn dictionary(&self) -> &Dictionary<'a, S> {
        &self.dictionary
    }

    /// The file type of a column of identifiers.
    #[must_use]
    pub fn file_type(&self, nullable: bool) -> Type {
        self.kind.file_type(nullable)
    }

    /// The file type of the result column `spec`.
    #[must_use]
    pub fn column_type(&self, spec: &ColumnSpec) -> Type {
        self.kind.column_type(spec)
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
        Ok(*self.form.get_or_init(|| IdForm {
            kind: self.kind,
            longest,
            average,
        }))
    }

    /// The identifier of `id`, as text.
    fn text(&self, id: u32) -> Result<String, DictionaryError> {
        Ok(self.dictionary.key(NodeId::new(id))?.to_string())
    }

    /// The identifiers of `ids`, in vectors of the length `ids` says it has.
    ///
    /// # Errors
    ///
    /// As [`form`](Self::form).
    pub fn ids(&self, ids: impl Iterator<Item = Option<u32>>) -> Result<Ids, DictionaryError> {
        let mut buf = Vec::new();
        let mut integer = |id: u32| -> Result<u64, DictionaryError> {
            buf.clear();
            self.dictionary.normalized_key(NodeId::new(id), &mut buf)?;
            let bytes: [u8; 8] = buf
                .as_slice()
                .try_into()
                .map_err(|_| DictionaryError::Corrupt("an integer key that is not 8 bytes"))?;
            Ok(u64::from_be_bytes(bytes))
        };
        Ok(match self.kind {
            Kind::Unsigned => Ids::Unsigned(each(ids, &mut integer)?),
            Kind::Signed => Ids::Signed(each(ids, |id| Ok((integer(id)? ^ SIGN).cast_signed()))?),
            Kind::Text => Ids::Text(each(ids, |id| self.text(id))?),
        })
    }
}

/// `f` of each id of `ids`, `None` where there is none.
fn each<T>(
    ids: impl Iterator<Item = Option<u32>>,
    mut f: impl FnMut(u32) -> Result<T, DictionaryError>,
) -> Result<Vec<Option<T>>, DictionaryError> {
    let mut out = Vec::with_capacity(ids.size_hint().0);
    for id in ids {
        out.push(id.map(&mut f).transpose()?);
    }
    Ok(out)
}

/// A value of each row of a column, by the row's number; `None` is a null.
pub type Read<'a, T> = Box<dyn Fn(usize) -> Option<T> + Send + Sync + 'a>;

/// The values of a column.
#[expect(missing_debug_implementations, reason = "functions")]
pub enum Cells<'a> {
    /// Nodes, by their numbers in the graph.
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

/// A column to write: its name, its type in the file and its values.
pub type Column<'a> = (&'a str, Type, Cells<'a>);

/// The columns of the result `table`, of the graph of `nodes`: of one of a row for each node,
/// `node` before its own.
pub fn of_result<'a, S: ByteSource>(
    table: &'a run::Table,
    nodes: &Nodes<'_, S>,
) -> Vec<Column<'a>> {
    fn read<'a, T: Copy + Send + Sync>(
        values: &'a NodeArray<T>,
        valid: Option<&'a Validity>,
    ) -> Read<'a, T> {
        Box::new(move |i| is_valid(valid, i).then(|| values[i]))
    }
    let each = (table.schema().domain == Domain::Nodes)
        .then(|| Cells::Node(Box::new(|i| u32::try_from(i).ok())))
        .map(|cells| ("node", nodes.file_type(false), cells));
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
        (spec.name, nodes.column_type(spec), cells)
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
    let types: Vec<Type> = columns.iter().map(|&(_, ty, _)| ty).collect();
    let file = format.bound(&types, rows as u64, BATCH, longest);
    Ok([("batch of rows", batch), ("buffers of the file", file)])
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
    let schema: Vec<(&str, Type)> = columns.iter().map(|&(name, ty, _)| (name, ty)).collect();
    let [(_, bytes), _] = written_from(format, nodes, (columns, rows))?;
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
                let values: Vec<Values<'_>> = batch.iter().map(Batch::values).collect();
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
    schema: &[(&str, Type)],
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

    fn values(&self) -> Values<'_> {
        match self {
            Self::Ids(v) => v.values(),
            Self::U32(v) => Values::U32(v),
            Self::U64(v) => Values::U64(v),
            Self::I64(v) => Values::I64(v),
            Self::F32(v) => Values::F32(v),
            Self::F64(v) => Values::F64(v),
            Self::Bool(v) => Values::Bool(v),
        }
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
