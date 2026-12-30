// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The result of an operation (ADR 0033): named, typed columns over a declared
//! [`Domain`], with the facts of its run.
//!
//! - Before the run, an entry declares its [`Schema`] from the call's parameters: the
//!   domain, each column ([`ColumnSpec`]) and each fact the kernel measures
//!   ([`FactSpec`]), each with a doc line.
//! - A kernel returns an [`Output`]: its columns and facts by name. [`Table::new`]
//!   checks it against the schema, so a result always has the schema its entry
//!   declared.
//! - The executor adds what it measured of the run ([`RunFacts`]). The facts never enter
//!   the key of a stored result; they are stored beside it (`docs/spec/eg-container.md`
//!   § 6), and [`Table::record`] and [`Table::recorded`] write and read them.
//! - Ranking and top-k ([`Table::top`]), the rows that a person sees first ([`First`]) and
//!   the sizes of groups ([`Table::groups`]) are written once, here.
//!
//! A column is held in memory as one array of its type, one value per row. Which rows of
//! a nullable column hold a value is its [`Validity`], a bitmap, in memory and when it is
//! stored: no value of a type stands for a null.

use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::fmt;
use std::ops::Range;

use everygraph_core::{
    InsufficientBudget, Memory, MemoryError, MemoryKind, MemoryReport, NodeArray, ReadMode,
    Reservation, SegVec, untracked,
};
use everygraph_format::columns::{ColumnType, TimeUnit};
use everygraph_format::container::ColumnDigest;
pub use everygraph_format::container::{Domain, Role};

use crate::edge_map::{Error, one_segment_mut};
use crate::operation::{REGIMES, Regime, Truncated};

/// The type of a result column.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResultColumnType {
    /// Node ids of the graph, graph-order numbers ([`Column::Node`]).
    Node,
    /// [`Column::U32`].
    U32,
    /// [`Column::U64`].
    U64,
    /// [`Column::I64`].
    I64,
    /// [`Column::F32`].
    F32,
    /// [`Column::F64`].
    F64,
    /// [`Column::Bool`].
    Bool,
}

impl ResultColumnType {
    /// Bytes of a value in memory.
    #[must_use]
    pub const fn bytes(self) -> u64 {
        match self {
            Self::Bool => 1,
            Self::Node | Self::U32 | Self::F32 => 4,
            Self::U64 | Self::I64 | Self::F64 => 8,
        }
    }
}

/// A column of the edges that a column of a result sums up. Its name or its type are those of
/// the graph file, so an interface shows them, not the entry's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EdgeColumn {
    /// The weight: the column has its name.
    Weight,
    /// The time: the column has its type.
    Time,
}

/// What a graph file calls the weight of its edges and in which unit it has their times.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EdgeNames {
    /// The name of the weight column.
    pub weight: Option<String>,
    /// The type of the times: timestamps, or whole numbers of their own.
    pub time: Option<ColumnType>,
}

impl EdgeNames {
    /// The name of the column `spec` of `schema` where a person sees it: that of the weight,
    /// unless another column of the table has it.
    #[must_use]
    pub fn name<'a>(&'a self, schema: &Schema, spec: &ColumnSpec) -> &'a str {
        let own = self.weight.as_deref();
        let own = own.filter(|_| spec.edge == Some(EdgeColumn::Weight));
        let taken = |own: &str| {
            // A column of nodes has beside it one of their types.
            let nodes = own.strip_suffix("_type").unwrap_or(own);
            let mut names = schema.columns.iter().map(|c| c.name);
            names.any(|name| [own, nodes].contains(&name)) || own == "rank"
        };
        own.filter(|own| !taken(own)).unwrap_or(spec.name)
    }

    /// The unit of the times of the column `spec`; `None` for a column of numbers.
    #[must_use]
    pub fn unit(&self, spec: &ColumnSpec) -> Option<TimeUnit> {
        match self.time {
            Some(ColumnType::Timestamp(unit)) if spec.edge == Some(EdgeColumn::Time) => Some(unit),
            _ => None,
        }
    }
}

/// A column of a result, before the run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ColumnSpec {
    /// The name (`docs/api-sketch.md` § 3.2).
    pub name: &'static str,
    /// Its type.
    pub ty: ResultColumnType,
    /// Whether a row may have no value in it (a node a search did not reach).
    pub nullable: bool,
    /// Whether it is the group key of the rows of the domain `rows`.
    pub group: bool,
    /// The column of the edges of the graph that it sums up, if it does.
    pub edge: Option<EdgeColumn>,
    /// One line for help, docstrings and the reference.
    pub doc: &'static str,
}

impl ColumnSpec {
    /// A column `name` of `ty`, never null, described by `doc`.
    #[must_use]
    pub const fn new(name: &'static str, ty: ResultColumnType, doc: &'static str) -> Self {
        Self {
            name,
            ty,
            nullable: false,
            group: false,
            edge: None,
            doc,
        }
    }

    /// The same, nullable.
    #[must_use]
    pub const fn nullable(self) -> Self {
        Self {
            nullable: true,
            ..self
        }
    }

    /// The same, the group key of its rows.
    #[must_use]
    pub const fn group(self) -> Self {
        Self {
            group: true,
            ..self
        }
    }

    /// The same, which sums up `column` of the edges.
    #[must_use]
    pub const fn of(self, column: EdgeColumn) -> Self {
        Self {
            edge: Some(column),
            ..self
        }
    }

    /// Its role in the stored descriptor.
    #[must_use]
    pub const fn role(&self) -> Role {
        match (self.group, self.ty) {
            (true, _) => Role::Group,
            (false, ResultColumnType::Node) => Role::Node,
            _ => Role::Value,
        }
    }

    /// The columns of the table of groups that this column of group numbers makes: the
    /// number, and the nodes of the group.
    #[must_use]
    pub const fn groups(self) -> [Self; 2] {
        [
            self.group(),
            Self::new("nodes", ResultColumnType::U32, "the nodes of the group"),
        ]
    }
}

/// What a person sees first of a result. A tie is in the order of the nodes in the graph.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum First {
    /// The rows with the highest value of this column.
    Highest(&'static str),
    /// The rows with the lowest value of this column.
    Lowest(&'static str),
    /// The groups with the most nodes, a row for each group ([`Table::groups`]), of these
    /// columns ([`ColumnSpec::groups`]).
    Groups(&'static [ColumnSpec; 2]),
    /// The rows as they are, in the order of this column, which says it all: no rank is shown.
    Order(&'static str),
}

impl First {
    /// The column that it reads of the result.
    #[must_use]
    pub const fn column(self) -> &'static str {
        match self {
            Self::Highest(column) | Self::Lowest(column) | Self::Order(column) => column,
            Self::Groups(columns) => columns[0].name,
        }
    }

    /// Its name in the listing of the operations: `highest`, `lowest`, `groups` or `order`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Highest(_) => "highest",
            Self::Lowest(_) => "lowest",
            Self::Groups(_) => "groups",
            Self::Order(_) => "order",
        }
    }
}

/// The type of a fact.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FactType {
    /// [`Fact::Count`].
    Count,
    /// [`Fact::Real`].
    Real,
    /// [`Fact::Bool`].
    Bool,
}

/// A fact of a run that the entry declares and its kernel measures: the iterations of
/// a convergence, the number of components.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FactSpec {
    /// The name, a key of the result's `meta`: lowercase words with underscores.
    pub name: &'static str,
    /// Its type.
    pub ty: FactType,
    /// One line for help, docstrings and the reference.
    pub doc: &'static str,
    /// How a person reads it, for one and for more than one, with `{}` for the value:
    /// the detail of the phase line; `None` for a fact not shown there.
    pub phrase: Option<(&'static str, &'static str)>,
    /// Whether it is in the `summary` of the result document and above the table.
    pub summary: bool,
}

impl FactSpec {
    /// A fact `name` of `ty`, described by `doc`, not shown.
    #[must_use]
    pub const fn new(name: &'static str, ty: FactType, doc: &'static str) -> Self {
        Self {
            name,
            ty,
            doc,
            phrase: None,
            summary: false,
        }
    }

    /// The same, shown as `one` or `many`.
    #[must_use]
    pub const fn phrase(self, one: &'static str, many: &'static str) -> Self {
        Self {
            phrase: Some((one, many)),
            ..self
        }
    }

    /// The same, in the summary.
    #[must_use]
    pub const fn summary(self) -> Self {
        Self {
            summary: true,
            ..self
        }
    }
}

/// The value of a fact.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fact {
    /// A count.
    Count(u64),
    /// A real number.
    Real(f64),
    /// Yes or no.
    Bool(bool),
}

impl Fact {
    /// Its type.
    #[must_use]
    pub const fn ty(self) -> FactType {
        match self {
            Self::Count(_) => FactType::Count,
            Self::Real(_) => FactType::Real,
            Self::Bool(_) => FactType::Bool,
        }
    }

    /// The fact of `ty` that `text` writes, as [`Display`](fmt::Display) writes it.
    #[must_use]
    pub fn parse(ty: FactType, text: &str) -> Option<Self> {
        match ty {
            FactType::Count => text.parse().ok().map(Self::Count),
            FactType::Real => text.parse().ok().map(Self::Real),
            FactType::Bool => text.parse().ok().map(Self::Bool),
        }
    }
}

/// Counts in decimal, reals as the shortest decimal that reads back to the same bits
/// (`docs/spec/eg-container.md` § 6).
impl fmt::Display for Fact {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Count(x) => write!(f, "{x}"),
            Self::Real(x) => write!(f, "{x}"),
            Self::Bool(x) => write!(f, "{x}"),
        }
    }
}

/// The result of a call before it runs: its domain, its columns, what a person sees first
/// and the facts its run measures, and whether a result on the whole graph is kept in the
/// graph file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Schema {
    /// What its rows are.
    pub domain: Domain,
    /// The columns, in order.
    pub columns: &'static [ColumnSpec],
    /// What a person sees first.
    pub first: First,
    /// The facts, in order.
    pub facts: &'static [FactSpec],
    /// Whether it is kept in the graph file (`docs/api-sketch.md` § 2.8).
    pub stored: bool,
    /// What the words in the names of its columns count, where a person can take one for
    /// another: said under the table, in the help and in the docstring.
    pub words: &'static [Word],
}

/// A word that is the name of a column, or its end after a `_`: `edges`, `in_edges`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Word {
    /// The word.
    pub name: &'static str,
    /// What it counts, with `{}` for the name of the weight column.
    pub counts: &'static str,
}

impl Word {
    /// Whether it is in the name of `column`.
    #[must_use]
    pub fn names(&self, column: &str) -> bool {
        let before = column.strip_suffix(self.name);
        before.is_some_and(|before| before.is_empty() || before.ends_with('_'))
    }

    /// What it counts, of the weight column `weight`.
    #[must_use]
    pub fn of(&self, weight: &str) -> String {
        self.counts.replace("{}", weight)
    }
}

impl Schema {
    /// One row per node, of `columns`, a person seeing `first` first, kept in the graph
    /// file, with no fact.
    #[must_use]
    pub const fn nodes(columns: &'static [ColumnSpec], first: First) -> Self {
        Self {
            domain: Domain::Nodes,
            columns,
            first,
            facts: &[],
            stored: true,
            words: &[],
        }
    }

    /// The same, whose columns' names have these `words`.
    #[must_use]
    pub const fn words(self, words: &'static [Word]) -> Self {
        Self { words, ..self }
    }

    /// The same, with `facts`.
    #[must_use]
    pub const fn facts(self, facts: &'static [FactSpec]) -> Self {
        Self { facts, ..self }
    }

    /// The same, not kept.
    #[must_use]
    pub const fn unstored(self) -> Self {
        Self {
            stored: false,
            ..self
        }
    }

    /// The columns that a person can rank by the rows shown first: those of numbers that are
    /// neither a node nor a group.
    pub fn orders(&self) -> impl Iterator<Item = &'static ColumnSpec> {
        let columns: &'static [ColumnSpec] = match self.first {
            First::Groups(columns) => columns,
            _ => self.columns,
        };
        let node = ResultColumnType::Node;
        (columns.iter()).filter(move |c| c.ty != node && c.ty != ResultColumnType::Bool && !c.group)
    }

    /// Bytes of its columns on `nodes` nodes, with the validity of each nullable one,
    /// for the domain `nodes`. The rows of another domain are not known before the run:
    /// its entry counts them in its holders.
    #[must_use]
    pub fn bytes(&self, nodes: u32) -> u64 {
        match self.domain {
            Domain::Nodes => self
                .columns
                .iter()
                .map(|c| {
                    let validity = if c.nullable {
                        Validity::bytes(nodes as usize)
                    } else {
                        0
                    };
                    c.ty.bytes() * u64::from(nodes) + validity
                })
                .sum(),
            _ => 0,
        }
    }
}

/// One column of a result in memory, one value per row in the order of its domain.
#[derive(Debug)]
pub enum Column {
    /// Node ids.
    Node(NodeArray<u32>),
    /// 32-bit integers.
    U32(NodeArray<u32>),
    /// 64-bit integers.
    U64(NodeArray<u64>),
    /// Signed 64-bit integers.
    I64(NodeArray<i64>),
    /// f32 values.
    F32(NodeArray<f32>),
    /// f64 values.
    F64(NodeArray<f64>),
    /// Yes or no; never null.
    Bool(NodeArray<bool>),
}

/// Which rows of a nullable column hold a value: bit `i % 64` of word `i / 64` is set
/// when row `i` does.
#[derive(Debug)]
pub struct Validity {
    words: NodeArray<u64>,
    rows: usize,
}

impl Validity {
    /// Bytes of the validity of `rows` rows.
    #[must_use]
    pub fn bytes(rows: usize) -> u64 {
        rows.div_ceil(64) as u64 * 8
    }

    /// The validity of `rows` rows, row `i` valid when `valid(i)`, in `memory`.
    ///
    /// # Errors
    ///
    /// The bitmap does not fit the budget.
    pub fn from_fn(
        memory: &Memory,
        rows: usize,
        valid: impl Fn(usize) -> bool + Sync,
    ) -> Result<Self, MemoryError> {
        let words = NodeArray::try_from_fn(memory, "validity", rows.div_ceil(64), |w| {
            let first = w * 64;
            (first..rows.min(first + 64))
                .filter(|&i| valid(i))
                .fold(0, |word, i| word | 1 << (i - first))
        })?;
        Ok(Self { words, rows })
    }

    /// The validity of `rows` rows, all but the rows that `nulls` gives, written on this thread.
    ///
    /// # Errors
    ///
    /// The bitmap does not fit the budget.
    pub fn without(
        memory: &Memory,
        rows: usize,
        nulls: impl Iterator<Item = usize>,
    ) -> Result<Self, MemoryError> {
        let mut words = SegVec::new(memory, "validity");
        words.try_resize(rows.div_ceil(64), u64::MAX)?;
        let words = words.into();
        let mut all = Self { words, rows };
        for i in (rows..rows.next_multiple_of(64)).chain(nulls) {
            all.set(i, false);
        }
        Ok(all)
    }

    /// Whether row `i` holds a value.
    #[must_use]
    pub fn get(&self, i: usize) -> bool {
        self.words[i / 64] >> (i % 64) & 1 == 1
    }

    /// Sets whether row `i` holds a value.
    pub fn set(&mut self, i: usize, valid: bool) {
        let bit = 1 << (i % 64);
        let word = &mut self.words[i / 64];
        *word = if valid { *word | bit } else { *word & !bit };
    }

    /// Its rows.
    #[must_use]
    pub fn len(&self) -> usize {
        self.rows
    }

    /// Whether it has no row.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rows == 0
    }
}

/// Whether row `i` of a column of validity `valid` (`None`: every row) holds a value.
#[must_use]
pub fn is_valid(valid: Option<&Validity>, i: usize) -> bool {
    valid.is_none_or(|v| v.get(i))
}

impl Column {
    /// Its type.
    #[must_use]
    pub const fn ty(&self) -> ResultColumnType {
        match self {
            Self::Node(_) => ResultColumnType::Node,
            Self::U32(_) => ResultColumnType::U32,
            Self::U64(_) => ResultColumnType::U64,
            Self::I64(_) => ResultColumnType::I64,
            Self::F32(_) => ResultColumnType::F32,
            Self::F64(_) => ResultColumnType::F64,
            Self::Bool(_) => ResultColumnType::Bool,
        }
    }

    /// Its rows.
    #[must_use]
    pub fn len(&self) -> usize {
        match self {
            Self::Node(v) | Self::U32(v) => v.len(),
            Self::U64(v) => v.len(),
            Self::I64(v) => v.len(),
            Self::F32(v) => v.len(),
            Self::F64(v) => v.len(),
            Self::Bool(v) => v.len(),
        }
    }

    /// Whether it has no row.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Row `i` as a number, for ordering and printing: `None` for a node id and for a
    /// row without a value by `valid`. A `bool` is 0 or 1.
    #[must_use]
    #[expect(
        clippy::cast_precision_loss,
        reason = "an order or a printed figure; integers above 2^53 round"
    )]
    pub fn number(&self, i: usize, valid: Option<&Validity>) -> Option<f64> {
        if !is_valid(valid, i) {
            return None;
        }
        match self {
            Self::Node(_) => None,
            Self::U32(v) => Some(f64::from(v[i])),
            Self::U64(v) => Some(v[i] as f64),
            Self::I64(v) => Some(v[i] as f64),
            Self::F32(v) => Some(f64::from(v[i])),
            Self::F64(v) => Some(v[i]),
            Self::Bool(v) => Some(f64::from(u8::from(v[i]))),
        }
    }

    /// Row `i` of an integer column or of node ids, `None` for a real, a `bool` and a
    /// row without a value by `valid`.
    #[must_use]
    pub fn integer(&self, i: usize, valid: Option<&Validity>) -> Option<i128> {
        if !is_valid(valid, i) {
            return None;
        }
        match self {
            Self::Node(v) | Self::U32(v) => Some(i128::from(v[i])),
            Self::U64(v) => Some(i128::from(v[i])),
            Self::I64(v) => Some(i128::from(v[i])),
            Self::F32(_) | Self::F64(_) | Self::Bool(_) => None,
        }
    }
}

/// What a kernel computed: its columns, the validity of those that have rows without a
/// value, and the facts of its run, by name. A call's [`Table`] checks them against the
/// entry's [`Schema`].
#[derive(Debug, Default)]
pub struct Output {
    /// The columns.
    pub columns: Vec<(&'static str, Column)>,
    /// The validity of a nullable column; a column not named here has a value in every
    /// row.
    pub valid: Vec<(&'static str, Validity)>,
    /// The facts its run measured.
    pub facts: Vec<(&'static str, Fact)>,
    /// How it was cut short, when it was.
    pub truncated: Option<Truncated>,
    /// The rows there were, when it has the first of them alone
    /// ([`Shown`](crate::operation::Shown)), in the order asked for.
    pub ranked: Option<u64>,
}

impl Output {
    /// One column, and no fact.
    #[must_use]
    pub fn column(name: &'static str, column: Column) -> Self {
        Self::columns(vec![(name, column)])
    }

    /// `columns`, and no fact.
    #[must_use]
    pub fn columns(columns: Vec<(&'static str, Column)>) -> Self {
        Self {
            columns,
            ..Self::default()
        }
    }

    /// The same, with the validity `valid` of its nullable columns.
    #[must_use]
    pub fn with_valid(self, valid: Vec<(&'static str, Validity)>) -> Self {
        Self { valid, ..self }
    }

    /// The same, with `facts`.
    #[must_use]
    pub fn with_facts(self, facts: Vec<(&'static str, Fact)>) -> Self {
        Self { facts, ..self }
    }
}

/// A change the executor made at a pass boundary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Adaptation {
    /// The pass after which it changed.
    pub pass: u64,
    /// What changed.
    pub what: String,
    /// Why.
    pub why: String,
}

/// What the executor measured of a run, one record per result. A fact not measured is
/// absent, never 0; no field holds a predicted time.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RunFacts {
    /// How the run read its lists.
    pub regime: Option<Regime>,
    /// How its data part was read: mapped, or streamed buffered or direct.
    pub read_mode: Option<ReadMode>,
    /// The share of the data part that was resident in memory when it began (#434).
    pub resident_share: Option<f64>,
    /// The threads it ran on.
    pub threads: Option<u32>,
    /// The bytes reserved for each purpose, at its peak, in name order.
    pub reserved: Vec<(String, u64)>,
    /// The memory the plan estimated for it.
    pub estimate: Option<u64>,
    /// The most bytes its budget held (`Budget::peak`).
    pub peak: Option<u64>,
    /// The most bytes the process's allocator held beyond the process's ledger during
    /// the run (`everygraph_core::untracked`); absent where no allocator counts.
    pub untracked: Option<u64>,
    /// The passes over the lists its plan counted, at most.
    pub passes_counted: Option<u64>,
    /// The passes its kernel made: its scans of the lists, of every node or of those
    /// that pass a filter. A frontier step is not a pass, so for a kernel that reads by
    /// frontiers (a search, k-core) `bytes_read` over it is not the bytes of a pass.
    pub passes: Option<u64>,
    /// The bytes its stream read, counted in the stream's own read path.
    pub bytes_read: Option<u64>,
    /// The wall time, in nanoseconds, during which at least one reader of its stream
    /// waited for a read: the read rate is `bytes_read` over it.
    pub read_ns: Option<u64>,
    /// Its fixed cost: the wall time, in nanoseconds, from the start of the call to its
    /// first phase (its graph's parts opened, its plan made, its stream opened). The call
    /// starts once it holds its graph: a wait for another call on the same graph, and
    /// the caller's own work such as a user's progress function, are not counted.
    pub fixed_ns: Option<u64>,
    /// Each change at a pass boundary, in order.
    pub adaptations: Vec<Adaptation>,
    /// Its wall time, in nanoseconds, from the start of the call, as for `fixed_ns`, to
    /// its end.
    pub wall_ns: Option<u64>,
    /// The processor time of the threads of its own pool, user and system, in
    /// nanoseconds, from its first phase to its end: the compute per byte is it over
    /// `bytes_read`. Other work in the process is not counted.
    pub cpu_ns: Option<u64>,
}

/// The names under which [`RunFacts`] are recorded, which no fact of an entry takes.
pub const RUN_FACTS: [&str; 13] = [
    "regime",
    "read_mode",
    "resident_share",
    "threads",
    "reserved",
    "memory",
    "passes",
    "bytes_read",
    "read_ns",
    "fixed_ns",
    "adaptation",
    "wall_ns",
    "cpu_ns",
];

impl RunFacts {
    /// Records what `report`, the budget of the run, saw: its peak, and the peak of each
    /// purpose of anonymous memory; and what `untracked`, started with the run, saw.
    pub fn measured(&mut self, report: &MemoryReport, untracked: &untracked::Measure) {
        self.peak = Some(report.peak);
        self.untracked = untracked.peak();
        self.reserved = report
            .purposes
            .iter()
            .filter(|p| p.kind == MemoryKind::Anonymous && p.peak > 0)
            .map(|p| (p.purpose.to_owned(), p.peak))
            .collect();
    }

    /// The relative error of the memory estimate (`docs/ux-contract.md` P-9):
    /// `(actual − estimate) / actual`; 0 when both are 0; `None` when the actual is 0
    /// and the estimate is not, or when either was not measured.
    #[must_use]
    #[expect(clippy::cast_precision_loss, reason = "a ratio of byte counts")]
    pub fn estimate_error(&self) -> Option<f64> {
        let (estimate, actual) = (self.estimate?, self.peak?);
        match (estimate, actual) {
            (0, 0) => Some(0.0),
            (_, 0) => None,
            _ => Some((actual as f64 - estimate as f64) / actual as f64),
        }
    }

    /// The read rate, in bytes per second: `bytes_read` over `read_ns`; `None` when
    /// either was not measured or no time passed.
    #[must_use]
    #[expect(clippy::cast_precision_loss, reason = "a rate of a few digits")]
    pub fn read_rate(&self) -> Option<f64> {
        let (bytes, ns) = (self.bytes_read?, self.read_ns.filter(|&ns| ns > 0)?);
        Some(bytes as f64 * 1e9 / ns as f64)
    }

    /// The compute per byte read, in processor seconds per GB (10^9 bytes): `cpu_ns`
    /// over `bytes_read`; `None` when either was not measured or no byte was read, and
    /// when `cpu_ns` is 0: below the clock's resolution (Windows counts a thread's
    /// processor time in ticks of about 15.6 ms), not a measured 0.
    #[must_use]
    #[expect(clippy::cast_precision_loss, reason = "a rate of a few digits")]
    pub fn compute_per_gb(&self) -> Option<f64> {
        let ns = self.cpu_ns.filter(|&ns| ns > 0)?;
        let bytes = self.bytes_read.filter(|&b| b > 0)?;
        Some(ns as f64 / bytes as f64)
    }

    /// The facts as the parameters of a record, by name without the record's prefix.
    fn write(&self, out: &mut BTreeMap<String, String>) {
        let mut put = |k: String, v: Option<String>| {
            if let Some(v) = v {
                out.insert(k, v);
            }
        };
        put(
            "regime".into(),
            self.regime.map(|r| regime_name(r).to_owned()),
        );
        put(
            "read_mode".into(),
            self.read_mode.map(|m| m.name().to_owned()),
        );
        put(
            "resident_share".into(),
            self.resident_share.map(|x| x.to_string()),
        );
        put("threads".into(), self.threads.map(|x| x.to_string()));
        for (purpose, bytes) in &self.reserved {
            put(format!("reserved.{purpose}"), Some(bytes.to_string()));
        }
        put(
            "memory.estimate".into(),
            self.estimate.map(|x| x.to_string()),
        );
        put("memory.peak".into(), self.peak.map(|x| x.to_string()));
        put(
            "memory.untracked".into(),
            self.untracked.map(|x| x.to_string()),
        );
        put(
            "passes.counted".into(),
            self.passes_counted.map(|x| x.to_string()),
        );
        put("passes.made".into(), self.passes.map(|x| x.to_string()));
        put("bytes_read".into(), self.bytes_read.map(|x| x.to_string()));
        put("read_ns".into(), self.read_ns.map(|x| x.to_string()));
        put("fixed_ns".into(), self.fixed_ns.map(|x| x.to_string()));
        for (k, a) in self.adaptations.iter().enumerate() {
            put(format!("adaptation.{k}.pass"), Some(a.pass.to_string()));
            put(format!("adaptation.{k}.what"), Some(a.what.clone()));
            put(format!("adaptation.{k}.why"), Some(a.why.clone()));
        }
        put("wall_ns".into(), self.wall_ns.map(|x| x.to_string()));
        put("cpu_ns".into(), self.cpu_ns.map(|x| x.to_string()));
    }

    /// The facts a record holds, by name without its prefix, as [`Table::record`] writes
    /// them; another name is left out, and a fact that does not read back is absent.
    pub fn recorded<'a>(facts: impl IntoIterator<Item = (&'a str, &'a str)>) -> Self {
        let mut run = Self::default();
        let mut adaptations: BTreeMap<u64, (Option<u64>, String, String)> = BTreeMap::new();
        for (k, v) in facts {
            let count = || v.parse::<u64>().ok();
            match k {
                "regime" => run.regime = REGIMES.iter().copied().find(|r| regime_name(*r) == v),
                "read_mode" => run.read_mode = ReadMode::from_name(v),
                "resident_share" => run.resident_share = v.parse().ok(),
                "threads" => run.threads = v.parse().ok(),
                "memory.estimate" => run.estimate = count(),
                "memory.peak" => run.peak = count(),
                "memory.untracked" => run.untracked = count(),
                "passes.counted" => run.passes_counted = count(),
                "passes.made" => run.passes = count(),
                "bytes_read" => run.bytes_read = count(),
                "read_ns" => run.read_ns = count(),
                "fixed_ns" => run.fixed_ns = count(),
                "wall_ns" => run.wall_ns = count(),
                "cpu_ns" => run.cpu_ns = count(),
                _ => {
                    if let Some(purpose) = k.strip_prefix("reserved.") {
                        run.reserved
                            .extend(count().map(|b| (purpose.to_owned(), b)));
                    } else if let Some((i, field)) = k
                        .strip_prefix("adaptation.")
                        .and_then(|rest| rest.split_once('.'))
                        .and_then(|(i, f)| Some((i.parse::<u64>().ok()?, f)))
                    {
                        let a = adaptations.entry(i).or_default();
                        match field {
                            "pass" => a.0 = count(),
                            "what" => v.clone_into(&mut a.1),
                            "why" => v.clone_into(&mut a.2),
                            _ => {}
                        }
                    }
                }
            }
        }
        run.adaptations = adaptations
            .into_values()
            .filter_map(|(pass, what, why)| {
                Some(Adaptation {
                    pass: pass?,
                    what,
                    why,
                })
            })
            .collect();
        run
    }
}

/// A regime by its name in a plan document (`docs/ux-contract.md` § 3.6).
#[must_use]
pub const fn regime_name(r: Regime) -> &'static str {
    match r {
        Regime::InMemory => "in_memory",
        Regime::Mapped => "mapped",
        Regime::Streamed => "streamed",
    }
}

/// A result: its schema, its columns in the schema's order, the facts its kernel
/// measured, and the facts the executor measured of its run.
#[derive(Debug)]
pub struct Table {
    schema: Schema,
    columns: Vec<Column>,
    valid: Vec<Option<Validity>>,
    facts: Vec<(&'static str, Fact)>,
    /// How it was cut short, when it was.
    pub truncated: Option<Truncated>,
    /// The rows there were, when it has the first of them alone, in the order asked for.
    pub ranked: Option<u64>,
    /// What the executor measured.
    pub run: RunFacts,
    /// The column sections of the graph file that the result depends on, beside its lists,
    /// each with the digest of the values that the run read, `None` when the file has none.
    /// A stored result names them as its inputs.
    pub inputs: Vec<(String, Option<ColumnDigest>)>,
}

impl Table {
    /// The result of `output` under `schema`.
    ///
    /// # Errors
    ///
    /// [`Error::Invalid`] when the columns are not the schema's, by name, type and
    /// order, with as many rows each (one per node of a `nodes` result of `nodes`
    /// nodes; one of a `one` result); when a validity is not of a nullable column, of
    /// its rows; or when a fact is not one of the schema's, of its type.
    pub fn new(schema: Schema, mut output: Output, nodes: u32) -> Result<Self, Error> {
        let names = output.columns.iter().map(|(n, c)| (*n, c.ty()));
        if !names.eq(schema.columns.iter().map(|c| (c.name, c.ty))) {
            return Err(Error::Invalid(
                "a result whose columns are not its schema's",
            ));
        }
        let rows = output.columns.first().map(|(_, c)| c.len());
        let fits = match schema.domain {
            Domain::Nodes => rows.is_none_or(|r| r as u64 == u64::from(nodes)),
            Domain::One => rows.is_none_or(|r| r == 1),
            _ => true,
        };
        if !fits || output.columns.iter().any(|(_, c)| Some(c.len()) != rows) {
            return Err(Error::Invalid("a result whose rows are not its domain's"));
        }
        for (name, fact) in &output.facts {
            if !schema
                .facts
                .iter()
                .any(|f| f.name == *name && f.ty == fact.ty())
            {
                return Err(Error::Invalid("a fact its schema does not declare"));
            }
        }
        let mut valid = Vec::new();
        for (spec, (_, column)) in schema.columns.iter().zip(&output.columns) {
            let at = output.valid.iter().position(|(n, _)| *n == spec.name);
            let v = at.map(|i| output.valid.swap_remove(i).1);
            if v.as_ref()
                .is_some_and(|v| !spec.nullable || v.len() != column.len())
            {
                return Err(Error::Invalid(
                    "a validity of a column that is not nullable, or of other rows",
                ));
            }
            valid.push(v);
        }
        if !output.valid.is_empty() {
            return Err(Error::Invalid("a validity of no column of the result"));
        }
        Ok(Self {
            schema,
            columns: output.columns.into_iter().map(|(_, c)| c).collect(),
            valid,
            facts: output.facts,
            truncated: output.truncated,
            ranked: output.ranked,
            run: RunFacts::default(),
            inputs: Vec::new(),
        })
    }

    /// Its schema.
    #[must_use]
    pub const fn schema(&self) -> &Schema {
        &self.schema
    }

    /// Each column with its spec and its validity (`None`: a value in every row), in
    /// order.
    pub fn columns(
        &self,
    ) -> impl ExactSizeIterator<Item = (&ColumnSpec, &Column, Option<&Validity>)> {
        self.schema
            .columns
            .iter()
            .zip(&self.columns)
            .zip(&self.valid)
            .map(|((s, c), v)| (s, c, v.as_ref()))
    }

    /// Its columns with their validity, by value, in order.
    #[must_use]
    pub fn into_columns(self) -> Vec<(ColumnSpec, Column, Option<Validity>)> {
        self.schema
            .columns
            .iter()
            .copied()
            .zip(self.columns)
            .zip(self.valid)
            .map(|((s, c), v)| (s, c, v))
            .collect()
    }

    /// Its rows.
    #[must_use]
    pub fn rows(&self) -> usize {
        self.columns.first().map_or(0, Column::len)
    }

    /// The facts its kernel measured, in the schema's order.
    pub fn facts(&self) -> impl Iterator<Item = (&FactSpec, Fact)> {
        self.schema
            .facts
            .iter()
            .filter_map(|f| Some((f, self.fact(f.name)?)))
    }

    /// Fact `name`, if measured.
    #[must_use]
    pub fn fact(&self, name: &str) -> Option<Fact> {
        self.facts.iter().find(|(n, _)| *n == name).map(|(_, f)| *f)
    }

    /// Every fact as the parameters of its record (`docs/spec/eg-container.md` § 6),
    /// by name without the prefix: the kernel's under their names, the executor's under
    /// the names of [`RUN_FACTS`].
    #[must_use]
    pub fn record(&self) -> BTreeMap<String, String> {
        let mut out: BTreeMap<String, String> = self
            .facts()
            .map(|(f, v)| (f.name.to_owned(), v.to_string()))
            .collect();
        self.run.write(&mut out);
        out
    }

    /// The same table with the facts `facts` hold, written by [`record`](Self::record): a
    /// fact of the schema that does not read back as its type is absent.
    #[must_use]
    pub fn recorded<'a>(mut self, facts: impl IntoIterator<Item = (&'a str, &'a str)>) -> Self {
        let facts: Vec<(&str, &str)> = facts.into_iter().collect();
        self.facts = self
            .schema
            .facts
            .iter()
            .filter_map(|f| {
                let (_, text) = facts.iter().find(|(n, _)| *n == f.name)?;
                Some((f.name, Fact::parse(f.ty, text)?))
            })
            .collect();
        self.run = RunFacts::recorded(
            facts
                .into_iter()
                .filter(|(n, _)| !self.schema.facts.iter().any(|f| f.name == *n)),
        );
        self
    }

    /// The first `n` of the rows `among` by `first`, that of its schema or of another of its
    /// columns, as [`top`] ranks them; of a result of groups, the rows of [`groups`](Self::groups) are
    /// those to show, not these. A column of node ids has no order: its rows are left out.
    ///
    /// # Errors
    ///
    /// The array of every row does not fit the budget.
    ///
    /// # Panics
    ///
    /// When it has no such column.
    pub fn top(
        &self,
        first: First,
        among: &Range<usize>,
        n: usize,
        memory: &Memory,
    ) -> Result<Ranked, InsufficientBudget> {
        let by = self.position(first.column());
        let (column, valid) = (&self.columns[by], self.valid[by].as_ref());
        let sign = if matches!(first, First::Lowest(_)) {
            -1.0
        } else {
            1.0
        };
        let value = |i| {
            let number = || column.number(i, valid);
            among.contains(&i).then(number).flatten().map(|x| sign * x)
        };
        top(column.len(), n, value, memory)
    }

    /// The position of its column `name`, which its schema declares.
    fn position(&self, name: &str) -> usize {
        self.schema
            .columns
            .iter()
            .position(|c| c.name == name)
            .expect("a schema's first rows are by one of its columns")
    }

    /// A row for each group of a result whose rows a person sees by group
    /// ([`First::Groups`]), as [`sizes`] orders them; `None` for another result.
    ///
    /// # Errors
    ///
    /// The table does not fit the budget.
    pub fn groups(&self, memory: &Memory) -> Result<Option<Self>, Error> {
        let First::Groups(columns) = self.schema.first else {
            return Ok(None);
        };
        let Column::U32(group) = &self.columns[self.position(columns[0].name)] else {
            return Err(Error::Invalid("groups that are not numbered by u32"));
        };
        let (number, nodes) = sizes(|| group.iter().copied(), memory)?;
        let schema = Schema {
            domain: Domain::Rows,
            columns,
            first: First::Highest(columns[1].name),
            facts: &[],
            stored: false,
            words: &[],
        };
        let columns = vec![
            (columns[0].name, Column::U32(number)),
            (columns[1].name, Column::U32(nodes)),
        ];
        Self::new(schema, Output::columns(columns), 0).map(Some)
    }
}

/// The groups that `numbers`, one for each node, puts the nodes in: the number of each group
/// that has a node, and its nodes, the most first, a tie by number. The numbers are dense
/// from 0: two arrays of 4 bytes for each number up to the greatest, and one more where a
/// number has no node.
///
/// # Errors
///
/// The arrays do not fit the budget.
pub fn sizes<I: Iterator<Item = u32>>(
    numbers: impl Fn() -> I,
    memory: &Memory,
) -> Result<(NodeArray<u32>, NodeArray<u32>), Error> {
    let len = numbers().max().map_or(0, |g| g as usize + 1);
    let mut nodes = NodeArray::try_from_fn(memory, "sizes of groups", len, |_| 0_u32)?;
    for g in numbers() {
        nodes[g as usize] += 1;
    }
    let filled = || (0_u32..).zip(nodes.iter()).filter(|(_, n)| **n > 0);
    let groups = filled().count();
    let mut order = NodeArray::try_from_fn(memory, "order of groups", groups, |_| 0_u32)?;
    let slots = one_segment_mut(&mut order)?;
    for (slot, (g, _)) in slots.iter_mut().zip(filled()) {
        *slot = g;
    }
    slots.sort_unstable_by_key(|&g| (Reverse(nodes[g as usize]), g));
    // The sizes in the order of their groups are the sizes in falling order.
    one_segment_mut(&mut nodes)?.sort_unstable_by_key(|&n| Reverse(n));
    if groups < len {
        nodes = NodeArray::try_from_fn(memory, "sizes of groups", groups, |i| nodes[i])?;
    }
    Ok((order, nodes))
}

/// The `n` of `rows` rows with the largest `value`, largest first, ties in row order,
/// rows without a value left out (`docs/api-sketch.md` § 2.12): a selection and a sort
/// of the `n`, in an array of the budget. The order is `f64::total_cmp`: a NaN ranks
/// above +inf, and a NaN with the sign bit set below -inf.
///
/// # Errors
///
/// The array of every row does not fit the budget.
pub fn top(
    rows: usize,
    n: usize,
    value: impl Fn(usize) -> Option<f64>,
    memory: &Memory,
) -> Result<Ranked, InsufficientBudget> {
    let held = memory.reserve("the rows of a top", MemoryKind::Anonymous, rows as u64 * 8)?;
    let value = |i: u64| value(row(i));
    let mut ids: Vec<u64> = (0..rows as u64).filter(|&i| value(i).is_some()).collect();
    let key = |i: u64| value(i).unwrap_or(f64::NEG_INFINITY);
    let order = |a: &u64, b: &u64| key(*b).total_cmp(&key(*a)).then(a.cmp(b));
    if n < ids.len() {
        ids.select_nth_unstable_by(n, order);
        ids.truncate(n);
    }
    ids.sort_unstable_by(order);
    Ok(Ranked {
        rows: ids,
        _held: held,
    })
}

fn row(i: u64) -> usize {
    usize::try_from(i).unwrap_or(usize::MAX)
}

/// Rows of a [`Table`] in the order of [`Table::top`], with the budget they hold.
#[derive(Debug)]
pub struct Ranked {
    /// The rows, largest first.
    pub rows: Vec<u64>,
    _held: Reservation,
}
