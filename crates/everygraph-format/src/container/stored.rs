// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Results in their stored form (`docs/spec/eg-container.md` § 6, "The stored form of a
//! result"): each column of a result is a property column (`docs/spec/eg-columns.md`)
//! under the result's name, its key holds the descriptor (the domain and each column's
//! role), and its record holds the facts of its run under [`FACTS`], which no key
//! parameter takes.

use std::collections::BTreeMap;
use std::fmt;

use everygraph_core::{ByteSink, ByteSource, ReadError, widen};

use super::layout::padded;
use super::read::{Container, Section};
use super::result::ResultKey;
use super::write::Writer;
use super::{BLOCK, ContainerError, Kind, Provenance};
use crate::columns::{
    ColumnError, ColumnLayout, ColumnReader, ColumnSpec, ColumnStats, ColumnType, ColumnWriter,
    MAX_RESULT_LAYOUT_BYTES, STATS_LEN, SectionNames,
};
use crate::verify::{AdjacencyFacts, Report};

/// The prefix of the parameters of a result's record that hold the facts of its run
/// (`run.iterations`): no key parameter takes it, and a look-up ignores them.
pub const FACTS: &str = "run.";
/// The prefix of the descriptor's parameters, which only [`ResultKey::describe`] sets.
pub(crate) const SCHEMA: &str = "schema.";
pub(crate) const DOMAIN: &str = "schema.domain";
const COLUMN: &str = "schema.column.";

/// What the rows of a result are (ADR 0033).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Domain {
    /// One row per node, in graph order; the node is the row's number.
    Nodes,
    /// One row per pair or edge.
    Pairs,
    /// The levels of a hierarchy.
    Levels,
    /// Rows keyed by a node id, alone or within a group key: only some nodes, or
    /// several rows per node.
    Rows,
    /// One row: scalars.
    One,
}

impl Domain {
    /// Every domain.
    pub(crate) const ALL: [Self; 5] = [
        Self::Nodes,
        Self::Pairs,
        Self::Levels,
        Self::Rows,
        Self::One,
    ];

    /// Its name in a key (`schema.domain`).
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Nodes => "nodes",
            Self::Pairs => "pairs",
            Self::Levels => "levels",
            Self::Rows => "rows",
            Self::One => "one",
        }
    }

    /// The domain named `name`.
    #[must_use]
    pub(crate) fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|d| d.name() == name)
    }
}

impl fmt::Display for Domain {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// What the values of a result's column are.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Role {
    /// Node ids of the graph: `uint32` below 2^32 nodes, `uint64` from there.
    Node,
    /// The group key of a row of the domain `rows`.
    Group,
    /// Any other value.
    Value,
}

impl Role {
    const ALL: [Self; 3] = [Self::Node, Self::Group, Self::Value];

    /// Its name in a key (`schema.column.<name>`).
    #[must_use]
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Node => "node",
            Self::Group => "group",
            Self::Value => "value",
        }
    }

    fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|r| r.name() == name)
    }
}

/// What a result's key says of its columns: the domain, and each column's role, in name
/// order. The order of the columns is the operation's (its registry entry), not the
/// key's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Descriptor {
    /// The domain.
    pub domain: Domain,
    /// Each column's name and role, in name order.
    pub columns: Vec<(String, Role)>,
}

impl Descriptor {
    /// The descriptor `parameters` hold; `None` when they hold no `schema.domain`.
    ///
    /// # Errors
    ///
    /// [`ContainerError::InvalidResult`] for a descriptor that breaks the rules of spec
    /// § 6: an unknown domain or role, another parameter under `schema.`, no column, or
    /// a `rows` result without a column of node ids.
    pub fn of(parameters: &BTreeMap<String, String>) -> Result<Option<Self>, ContainerError> {
        let Some(domain) = parameters.get(DOMAIN) else {
            return Ok(None);
        };
        let domain = Domain::parse(domain).ok_or(ContainerError::InvalidResult(
            "a descriptor of an unknown domain",
        ))?;
        let mut columns = Vec::new();
        for (k, v) in parameters.range(SCHEMA.to_owned()..) {
            if !k.starts_with(SCHEMA) {
                break;
            }
            if k == DOMAIN {
                continue;
            }
            let name = k.strip_prefix(COLUMN).filter(|n| !n.is_empty()).ok_or(
                ContainerError::InvalidResult(
                    "a parameter under schema. that is neither the domain nor a column",
                ),
            )?;
            let role = Role::parse(v)
                .ok_or(ContainerError::InvalidResult("a column of an unknown role"))?;
            columns.push((name.to_owned(), role));
        }
        if columns.is_empty() {
            return Err(ContainerError::InvalidResult("a result without a column"));
        }
        if domain == Domain::Rows && !columns.iter().any(|(_, r)| *r == Role::Node) {
            return Err(ContainerError::InvalidResult(
                "a result of the domain rows without a column of node ids",
            ));
        }
        Ok(Some(Self { domain, columns }))
    }

    /// Whether the descriptor `parameters` hold, if any, is in the vocabulary of this
    /// version: a known domain, known roles, and no other parameter under `schema.`. A
    /// result whose descriptor is not is of a later version: listed, never served, and
    /// not checked (spec § 6).
    #[must_use]
    pub(crate) fn is_known(parameters: &BTreeMap<String, String>) -> bool {
        parameters
            .range(SCHEMA.to_owned()..)
            .take_while(|(k, _)| k.starts_with(SCHEMA))
            .all(|(k, v)| match k.strip_prefix(COLUMN) {
                Some(name) => !name.is_empty() && Role::parse(v).is_some(),
                None => k == DOMAIN && Domain::parse(v).is_some(),
            })
    }

    /// Writes the descriptor into `parameters`.
    pub(crate) fn write(&self, parameters: &mut BTreeMap<String, String>) {
        parameters.insert(DOMAIN.to_owned(), self.domain.name().to_owned());
        for (name, role) in &self.columns {
            parameters.insert(format!("{COLUMN}{name}"), role.name().to_owned());
        }
    }

    /// The role of column `name`, if the result has it.
    #[must_use]
    pub(crate) fn role(&self, name: &str) -> Option<Role> {
        let at = self.columns.binary_search_by(|(n, _)| (**n).cmp(name));
        at.ok().map(|at| self.columns[at].1)
    }
}

impl From<ColumnError> for ContainerError {
    fn from(e: ColumnError) -> Self {
        column_error(e)
    }
}

fn column_error(e: ColumnError) -> ContainerError {
    match e {
        ColumnError::Container(e) => e,
        ColumnError::Read(e) => ContainerError::Read(e),
        ColumnError::Invalid(why) | ColumnError::Unsupported(why) | ColumnError::Input(why) => {
            ContainerError::InvalidResult(why)
        }
        _ => ContainerError::InvalidResult("a column of a result cannot be read"),
    }
}

/// A result in its stored form, found by [`Container::find_columns`]: its record and its
/// descriptor. Its columns are read one at a time through [`column`](Self::column).
#[derive(Debug)]
pub struct ResultColumns<'a, S> {
    file: &'a Container<S>,
    name: String,
    provenance: Provenance,
    descriptor: Descriptor,
}

impl<'a, S: ByteSource> ResultColumns<'a, S> {
    /// The result's name, `results/<operation>/<key>`.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Its record: the key, the facts of its run, the engine, the times and the inputs.
    #[must_use]
    pub const fn provenance(&self) -> &Provenance {
        &self.provenance
    }

    /// Its domain and the roles of its columns.
    #[must_use]
    pub const fn descriptor(&self) -> &Descriptor {
        &self.descriptor
    }

    /// The facts of its run, by name without [`FACTS`], in name order.
    pub fn facts(&self) -> impl Iterator<Item = (&str, &str)> {
        facts(&self.provenance)
    }

    /// Column `column`, its layout read and checked.
    ///
    /// # Errors
    ///
    /// [`ContainerError::InvalidResult`] for a column the descriptor does not name, one
    /// whose sections are missing, do not refer to the result's record or break their
    /// layout; [`ContainerError::Read`].
    pub fn column(&self, column: &str) -> Result<ResultColumn<'a, S>, ContainerError> {
        if self.descriptor.role(column).is_none() {
            return Err(ContainerError::InvalidResult(
                "a column the result's key does not name",
            ));
        }
        let names = SectionNames::new(&self.name, column);
        let record = format!("{}.provenance", self.name);
        let ours = |name: &str, kind| {
            self.file
                .get(name)
                .is_some_and(|e| e.kind == kind && e.provenance.as_deref() == Some(&record))
        };
        if !ours(&names.column, Kind::COLUMN) || !ours(&names.layout, Kind::COLUMN_LAYOUT) {
            return Err(ContainerError::InvalidResult(
                "a column of a result without its sections, or with another record",
            ));
        }
        let layout = read_layout(self.file, &names.layout)?;
        if layout.name() != column {
            return Err(ContainerError::InvalidResult(
                "a column of a result whose Arrow field has another name",
            ));
        }
        Ok(ResultColumn {
            layout,
            section: self.file.section(&names.column)?,
        })
    }
}

/// The parameters of `record` under [`FACTS`], with the prefix taken off.
pub(crate) fn facts(record: &Provenance) -> impl Iterator<Item = (&str, &str)> {
    record
        .parameters
        .range(FACTS.to_owned()..)
        .map_while(|(k, v)| Some((k.strip_prefix(FACTS)?, v.as_str())))
}

/// The layout section `name`, read and parsed. The largest it reads,
/// [`MAX_RESULT_LAYOUT_BYTES`], holds 256 KiB: a holder of a fixed size, which the
/// process's part of the reserve covers (ADR 0035, decision 1).
fn read_layout<S: ByteSource>(
    file: &Container<S>,
    name: &str,
) -> Result<ColumnLayout, ContainerError> {
    let section = file.section(name)?;
    if section.len() > MAX_RESULT_LAYOUT_BYTES {
        return Err(ContainerError::InvalidResult(
            "a layout of a result's column over 64 KiB",
        ));
    }
    let mut bytes = vec![0; usize::try_from(section.len()).unwrap_or(0)];
    section.read_at(0, &mut bytes)?;
    ColumnLayout::parse(&bytes).map_err(column_error)
}

/// One column of a stored result: its layout, and its section.
#[derive(Debug)]
pub struct ResultColumn<'a, S> {
    layout: ColumnLayout,
    section: Section<'a, S>,
}

impl<'a, S: ByteSource> ResultColumn<'a, S> {
    /// Its layout: the Arrow field (name, type, nullable), the rows and the batches.
    #[must_use]
    pub const fn layout(&self) -> &ColumnLayout {
        &self.layout
    }

    /// The column, its framing checked against the layout, for reading its values.
    ///
    /// # Errors
    ///
    /// [`ContainerError::InvalidResult`] for framing that breaks the layout;
    /// [`ContainerError::Read`].
    pub fn open(&self) -> Result<ColumnReader<'_, &Section<'a, S>>, ContainerError> {
        ColumnReader::open(&self.layout, &self.section).map_err(column_error)
    }
}

impl<S: ByteSource> Container<S> {
    /// The result stored under `key` in its stored form; `None` when there is none, when
    /// `key` is of another graph than this file's, or when an input it names has changed
    /// since (spec § 6). The facts of its run do not take part in the look-up. Reads the
    /// record and the records of the columns it read, not its columns.
    ///
    /// # Errors
    ///
    /// [`ContainerError::InvalidResult`] for a key without a descriptor; the errors of
    /// [`read_provenance`](Self::read_provenance) and
    /// [`graph_identity`](Self::graph_identity).
    pub fn find_columns(
        &self,
        key: &ResultKey,
    ) -> Result<Option<ResultColumns<'_, S>>, ContainerError> {
        let descriptor = key
            .descriptor()?
            .ok_or(ContainerError::InvalidResult("a key without a descriptor"))?;
        if key.graph() != self.graph_identity()? {
            return Ok(None);
        }
        let name = key.section_name()?;
        let record = format!("{name}.provenance");
        if self.get(&name).is_some() || self.get(&record).is_none_or(|e| e.kind != Kind::PROVENANCE)
        {
            return Ok(None);
        }
        let provenance = self.read_provenance(&record)?;
        if !key.matches(&provenance) || !self.changed_inputs(&provenance)?.is_empty() {
            return Ok(None);
        }
        Ok(Some(ResultColumns {
            file: self,
            name,
            provenance,
            descriptor,
        }))
    }

    /// The result a listing found in its stored form ([`Form::Columns`]), whatever its
    /// key, for checks and listings; a result is served for a request only by
    /// [`find_columns`](Self::find_columns).
    ///
    /// [`Form::Columns`]: super::Form::Columns
    ///
    /// # Errors
    ///
    /// [`ContainerError::InvalidResult`] for a record without a valid descriptor.
    pub fn listed_columns(
        &self,
        listed: &super::ListedResult,
    ) -> Result<ResultColumns<'_, S>, ContainerError> {
        let descriptor = Descriptor::of(&listed.provenance.parameters)?.ok_or(
            ContainerError::InvalidResult("a result without a descriptor"),
        )?;
        Ok(ResultColumns {
            file: self,
            name: listed.name.clone(),
            provenance: listed.provenance.clone(),
            descriptor,
        })
    }
}

/// Bytes of the longest section names of a result and of their entries in the table of
/// contents, each (spec § 4 and § 6): 72 bytes, and `results/<operation>/<32 digits>/layout/<column>`.
const RESULT_ENTRY: u64 = 200;

/// The most that a file grows by when it keeps a result of `columns` columns and `rows`
/// rows whose values take `values` bytes, committed by a [`Writer`]: `table` is the
/// length of its table of contents ([`Container::table_bytes`]), which each commit writes
/// again. Counted in blocks: the record; for each column its layout and its statistics,
/// the head and the tail of its Arrow file, and the head and the padding of each batch.
#[must_use]
pub fn result_room(table: u64, columns: u64, rows: u64, values: u64) -> u64 {
    let batches = rows.div_ceil(ColumnType::UInt64.default_batch_rows());
    let blocks = 1 + columns * (4 + 2 * batches);
    let table = table + (1 + 3 * columns) * RESULT_ENTRY;
    values + blocks * BLOCK + padded(0, table)
}

impl<S: ByteSink> Writer<S> {
    /// Starts the result of `key` in its stored form: its record, with the key's
    /// parameters and `about`'s engine, times, inputs and facts. A result already stored
    /// under `key`, in either form, is removed with its columns and parts. Its columns
    /// follow, each through [`result_column`](Self::result_column); nothing is a stored
    /// result until [`commit`](Self::commit).
    ///
    /// # Errors
    ///
    /// [`ContainerError::InvalidResult`] for a key without a descriptor, and as
    /// [`add_result`](Self::add_result).
    pub fn begin_result(
        &mut self,
        key: &ResultKey,
        about: &Provenance,
    ) -> Result<(), ContainerError> {
        if key.descriptor()?.is_none() {
            return Err(ContainerError::InvalidResult(
                "a result in its stored form has a descriptor in its key",
            ));
        }
        self.replace_result(key, about).map(drop)
    }

    /// Starts column `spec.name` of the result of `key`, begun by
    /// [`begin_result`](Self::begin_result): the sections `<result>/arrow/<column>`,
    /// `<result>/layout/<column>` and `<result>/stats/<column>`, with the result's
    /// record.
    ///
    /// # Errors
    ///
    /// [`ColumnError::Input`] when the result was not begun, its key does not name the
    /// column, a column of node ids is not `uint32` or `uint64`, or a column of node
    /// ids or group keys of a `rows` result is nullable; [`ColumnError::TooLarge`] for
    /// more batches than a layout of 64 KiB holds; then as [`ColumnWriter::begin`].
    pub fn result_column(
        &mut self,
        key: &ResultKey,
        spec: &ColumnSpec<'_>,
    ) -> Result<ColumnWriter<'_, S>, ColumnError> {
        let name = key.section_name()?;
        let record = format!("{name}.provenance");
        if self.get(&record).is_none() {
            return Err(ColumnError::Input(
                "a column of a result is added after its begin_result",
            ));
        }
        let descriptor = key.descriptor()?.ok_or(ColumnError::Input(
            "a result in its stored form has a descriptor in its key",
        ))?;
        let role = descriptor.role(spec.name).ok_or(ColumnError::Input(
            "a column the result's key does not name",
        ))?;
        if role == Role::Node && !matches!(spec.ty, ColumnType::UInt32 | ColumnType::UInt64) {
            return Err(ColumnError::Input(
                "a column of node ids is uint32 or uint64",
            ));
        }
        if role != Role::Value && descriptor.domain == Domain::Rows && spec.nullable {
            return Err(ColumnError::Input(
                "the node ids and group keys of a rows result are never null",
            ));
        }
        if spec.layout_bytes() > MAX_RESULT_LAYOUT_BYTES {
            return Err(ColumnError::TooLarge(
                "the layout of a result's column would exceed 64 KiB",
            ));
        }
        ColumnWriter::begin_named(
            self,
            SectionNames::new(&name, spec.name),
            spec,
            Some(&record),
        )
    }
}

/// The stored results of `file` beyond what each column's own check covers (spec § 6):
/// the descriptor; each column it names with its sections, and no other; a column of
/// node ids `uint32` or `uint64`, below the node count by its statistics; one row per
/// node in a `nodes` result, one row in a `one` result, as many rows in every column;
/// no null among the node ids and group keys of a `rows` result. `adjacencies` are the
/// facts of the adjacencies checked before.
///
/// # Errors
///
/// [`ReadError::Backend`] when the file cannot be read.
pub(crate) fn verify_results<S: ByteSource>(
    file: &Container<S>,
    adjacencies: &[AdjacencyFacts],
    report: &mut Report,
) -> Result<(), ReadError> {
    let listed = match file.results() {
        Ok(listed) => listed,
        Err(ContainerError::Read(e @ ReadError::Backend(_))) => return Err(e),
        Err(e) => {
            report.problem(None, format!("the stored results cannot be listed: {e}"));
            return Ok(());
        }
    };
    let nodes = adjacencies
        .iter()
        .find(|a| a.name == super::GRAPH_ADJACENCY)
        .map(|a| u64::from(a.nodes));
    for listed in &listed {
        let name = listed.name.as_str();
        match listed.form {
            super::Form::Columns => {}
            super::Form::Unknown => {
                report
                    .unchecked
                    .push(format!("{name}: a descriptor of a later version"));
                continue;
            }
            super::Form::Damaged => {
                report.problem(Some(name), "the record of a result cannot be read");
                continue;
            }
            super::Form::Parts | super::Form::Values => {
                let columns = format!("{name}/arrow/");
                let from = file.entries().partition_point(|e| *e.name < *columns);
                let first = file.entries().get(from);
                if first.is_some_and(|e| e.name.starts_with(&columns)) {
                    report.problem(
                        Some(name),
                        "a section of typed values beside the columns of a result",
                    );
                }
                continue;
            }
        }
        let result = match file.listed_columns(listed) {
            Ok(r) => r,
            Err(e) => {
                report.problem(Some(name), e.to_string());
                continue;
            }
        };
        match check_result(file, &result, nodes.filter(|_| listed.of_this_graph)) {
            Ok(()) => {}
            Err(ContainerError::Read(e @ ReadError::Backend(_))) => return Err(e),
            Err(e) => report.problem(Some(name), e.to_string()),
        }
    }
    Ok(())
}

/// One stored result, as [`verify_results`] checks it; `nodes`, the node count of its
/// graph when this file holds that graph.
fn check_result<S: ByteSource>(
    file: &Container<S>,
    result: &ResultColumns<'_, S>,
    nodes: Option<u64>,
) -> Result<(), ContainerError> {
    let invalid = ContainerError::InvalidResult;
    let prefix = format!("{}/", result.name);
    let from = file.entries().partition_point(|e| *e.name < *prefix);
    for e in file.entries()[from..]
        .iter()
        .take_while(|e| e.name.starts_with(&prefix))
    {
        let column = ["arrow/", "layout/", "stats/"]
            .iter()
            .find_map(|role| e.name[prefix.len()..].strip_prefix(role));
        if column.is_none_or(|c| result.descriptor.role(c).is_none()) {
            return Err(invalid(
                "a section under a result that is not one of its columns",
            ));
        }
    }
    let domain = result.descriptor.domain;
    let mut rows = None;
    for (name, role) in &result.descriptor.columns {
        let column = result.column(name)?;
        let layout = column.layout();
        if *rows.get_or_insert(layout.rows()) != layout.rows() {
            return Err(invalid("columns of one result with different row counts"));
        }
        let nulls: u64 = layout.batches().iter().map(|b| b.null_count).sum();
        if *role != Role::Value && domain == Domain::Rows && nulls > 0 {
            return Err(invalid("a null node id or group key in a rows result"));
        }
        if *role == Role::Node {
            if !matches!(layout.ty(), ColumnType::UInt32 | ColumnType::UInt64) {
                return Err(invalid("a column of node ids that is not uint32 or uint64"));
            }
            let stats = SectionNames::new(&result.name, name).stats;
            let section = file.section(&stats)?;
            let mut stats = [0; STATS_LEN];
            if section.len() != widen(stats.len()) {
                return Err(invalid("a statistics section that is not 112 bytes"));
            }
            section.read_at(0, &mut stats)?;
            let stats = ColumnStats::parse(&stats, layout).map_err(column_error)?;
            let most = stats
                .range
                .map(|(_, max)| u64::from_le_bytes(max[..8].try_into().unwrap_or_default()));
            if let (Some(most), Some(n)) = (most, nodes)
                && most >= n
            {
                return Err(invalid("a node id past the graph's last node"));
            }
        }
    }
    let rows = rows.unwrap_or(0);
    match (domain, nodes) {
        (Domain::Nodes, Some(n)) if rows != n => Err(invalid(
            "a nodes result whose rows are not the graph's nodes",
        )),
        (Domain::One, _) if rows != 1 => Err(invalid("a one-row result of another row count")),
        _ => Ok(()),
    }
}
