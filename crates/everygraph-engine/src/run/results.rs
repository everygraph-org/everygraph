// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Results kept in the graph file (`docs/api-sketch.md` § 2.8): their key, their lookup, and
//! their writing.

use everygraph_core::{ByteSink, ByteSource, Memory, NodeArray};
use everygraph_format::columns::{
    Bits, ColumnReader as Stored, ColumnSpec as StoredSpec, ColumnType as StoredType, Fixed, Values,
};
use everygraph_format::container::{
    Container, ContainerError, FACTS, GraphIdentity, Provenance, ResultColumns, ResultKey, Section,
    Writer,
};
use everygraph_kernels::edge_map::Error;
use everygraph_kernels::operation::{Call, DETERMINISTIC, Shape};
use everygraph_kernels::result::{
    Column, ColumnSpec, Domain, Output, ResultColumnType, RunFacts, Schema, Table, Validity,
    regime_name,
};
use serde_json::{Value, json};

use super::RunError;
use crate::hints::recorded_call;
#[cfg(doc)]
use crate::planner;
use crate::weights;

/// The key the result of `call` on the graph `graph`, `directed` or not, is kept under:
/// every run is deterministic, and the key describes the columns of the result the file
/// keeps.
///
/// # Errors
///
/// As [`ResultKey::with`], for a parameter the key cannot hold.
pub fn key(call: &Call, graph: GraphIdentity, directed: bool) -> Result<ResultKey, ContainerError> {
    described(call, graph, &kept_schema(call, directed))
}

/// The key of the result of `call` on `graph`, of `schema`.
fn described(
    call: &Call,
    graph: GraphIdentity,
    schema: &Schema,
) -> Result<ResultKey, ContainerError> {
    // The key's own field holds whether the result is deterministic.
    call.parameters()
        .into_iter()
        .filter(|(name, _)| *name != DETERMINISTIC)
        .try_fold(
            ResultKey::new(
                graph,
                call.name(),
                call.entry().version,
                call.deterministic(),
            )?,
            |key, (name, value)| key.with(name, &value),
        )?
        .describe(
            schema.domain,
            schema.columns.iter().map(|c| (c.name, c.role())),
        )
}

/// The result `call` gives on a graph that is `directed` or not, as the file keeps it.
fn kept_schema(call: &Call, directed: bool) -> Schema {
    call.result(Shape {
        directed,
        in_lists: false,
    })
}

/// The result of `call` on the graph of `file`, a graph of `nodes` nodes that is
/// `directed` or not, if the file keeps one: each column checked against its hash and
/// read into `memory`, with its validity and the facts of the run that made it. A
/// column of node ids may be stored as `uint32` or `uint64` (`eg-container.md` § 6).
///
/// # Errors
///
/// [`RunError::Stored`] for a result that is damaged, or whose columns are not of the
/// types its key's schema gives (a result the key names is the operation's);
/// [`RunError::Kernel`] with [`Error::Memory`] when its values do not fit the budget.
pub fn stored<S: ByteSource>(
    file: &Container<S>,
    call: &Call,
    directed: bool,
    nodes: u32,
    memory: &Memory,
) -> Result<Option<Table>, RunError> {
    let Some(found) = find(file, call, directed, nodes)? else {
        return Ok(None);
    };
    let schema = kept_schema(call, directed);
    let unlike = ContainerError::InvalidResult("a stored result unlike its schema");
    let mut output = Output::default();
    for spec in schema.columns {
        let column = found.column(spec.name)?;
        let layout = column.layout();
        let wide_nodes = spec.ty == ResultColumnType::Node && layout.ty() == StoredType::UInt64;
        if (layout.ty() != stored_type(spec.ty) && !wide_nodes)
            || layout.nullable() != spec.nullable
        {
            return Err(unlike.into());
        }
        for section in ["arrow", "layout"] {
            file.verify(&format!("{}/{section}/{}", found.name(), spec.name))?;
        }
        let rows = usize::try_from(layout.rows())
            .map_err(|_| Error::Invalid("a result longer than the address space"))?;
        let read = column.open()?;
        let values = match spec.ty {
            ResultColumnType::Node if wide_nodes => {
                let wide: NodeArray<u64> = read_values(&read, rows, memory)?;
                // A null row stores 0; every other is a node of the graph.
                if wide.iter().any(|&v| v >= u64::from(nodes)) && nodes > 0 {
                    return Err(unlike.into());
                }
                let narrow = |v: usize| u32::try_from(wide[v]).unwrap_or(u32::MAX);
                Column::Node(NodeArray::try_from_fn(
                    memory,
                    "stored result",
                    rows,
                    narrow,
                )?)
            }
            ResultColumnType::Node => Column::Node(read_values(&read, rows, memory)?),
            ResultColumnType::U32 => Column::U32(read_values(&read, rows, memory)?),
            ResultColumnType::U64 => Column::U64(read_values(&read, rows, memory)?),
            ResultColumnType::I64 => Column::I64(read_values(&read, rows, memory)?),
            ResultColumnType::F32 => Column::F32(read_values(&read, rows, memory)?),
            ResultColumnType::F64 => Column::F64(read_values(&read, rows, memory)?),
            ResultColumnType::Bool => Column::Bool(read_bools(&read, rows, memory)?),
        };
        if spec.nullable {
            output
                .valid
                .push((spec.name, read_validity(&read, rows, memory)?));
        }
        output.columns.push((spec.name, values));
    }
    let table = Table::new(schema, output, nodes).map_err(|_| unlike)?;
    Ok(Some(table.recorded(found.facts())))
}

/// Rows read at a time for their validity.
const VALID_ROWS: usize = 1 << 12;

/// The format's type of a column of `ty`: node ids are written `uint32` below 2^32
/// nodes, which every graph of this version has.
fn stored_type(ty: ResultColumnType) -> StoredType {
    match ty {
        ResultColumnType::Node | ResultColumnType::U32 => StoredType::UInt32,
        ResultColumnType::U64 => StoredType::UInt64,
        ResultColumnType::I64 => StoredType::Int64,
        ResultColumnType::F32 => StoredType::Float32,
        ResultColumnType::F64 => StoredType::Float64,
        ResultColumnType::Bool => StoredType::Bool,
    }
}

/// The `rows` values of `column`; a null row reads as the zero it stores.
fn read_values<T: Fixed + Default + Send>(
    column: &Stored<'_, &Section<'_, impl ByteSource>>,
    rows: usize,
    memory: &Memory,
) -> Result<NodeArray<T>, RunError> {
    let mut values = NodeArray::try_from_fn(memory, "stored result", rows, |_| T::default())?;
    let mut first = 0;
    for segment in values.segments_mut() {
        column.read(first, segment)?;
        first += segment.len() as u64;
    }
    Ok(values)
}

/// The `rows` values of a `bool` column.
fn read_bools(
    column: &Stored<'_, &Section<'_, impl ByteSource>>,
    rows: usize,
    memory: &Memory,
) -> Result<NodeArray<bool>, RunError> {
    let mut values = NodeArray::try_from_fn(memory, "stored result", rows, |_| false)?;
    let mut first = 0;
    for segment in values.segments_mut() {
        column.read_bools(first, segment)?;
        first += segment.len() as u64;
    }
    Ok(values)
}

/// Which of the `rows` rows of `column` hold a value.
fn read_validity(
    column: &Stored<'_, &Section<'_, impl ByteSource>>,
    rows: usize,
    memory: &Memory,
) -> Result<Validity, RunError> {
    let mut validity = Validity::from_fn(memory, rows, |_| true)?;
    let mut valid = [true; VALID_ROWS];
    for first in (0..rows).step_by(VALID_ROWS) {
        let valid = &mut valid[..VALID_ROWS.min(rows - first)];
        column.read_valid(first as u64, valid)?;
        for (i, &ok) in valid.iter().enumerate() {
            if !ok {
                validity.set(first + i, false);
            }
        }
    }
    Ok(validity)
}

/// The facts of the run that made the result [`stored`] serves of `call` on the graph
/// of `file`, of `nodes` nodes and `directed` or not, if it serves one, without reading
/// its values: whether there is one is what [`planner::GraphFacts::kept`] must be, and the
/// facts are what [`planner::Plan::with_measured`] shows.
///
/// # Errors
///
/// As [`stored`], for the key and the table of the file.
pub fn kept<S: ByteSource>(
    file: &Container<S>,
    call: &Call,
    directed: bool,
    nodes: u32,
) -> Result<Option<RunFacts>, RunError> {
    Ok(find(file, call, directed, nodes)?.map(|found| RunFacts::recorded(found.facts())))
}

/// The kept result of `call` that [`stored`] serves: one of `nodes` rows when its
/// domain is the nodes, and one that names the column that it weighs the pairs by. One that
/// names none was made by a build that did not read it. Reads its record and the layout of
/// its first column.
fn find<'f, S: ByteSource>(
    file: &'f Container<S>,
    call: &Call,
    directed: bool,
    nodes: u32,
) -> Result<Option<ResultColumns<'f, S>>, RunError> {
    if !kept_schema(call, directed).stored {
        return Ok(None);
    }
    // A file that records no graph identity keeps no result (`eg-container.md` § 6).
    let graph = match file.graph_identity() {
        Ok(graph) => graph,
        Err(ContainerError::NoIdentity) => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let schema = kept_schema(call, directed);
    let Some(found) = file.find_columns(&key(call, graph, directed)?)? else {
        return Ok(None);
    };
    if !names_what_it_read(file, call, directed, found.provenance())? {
        return Ok(None);
    }
    // A result of the domain nodes has one row per node: its first column says.
    if let (Domain::Nodes, Some(first)) = (schema.domain, schema.columns.first())
        && found.column(first.name)?.layout().rows() != u64::from(nodes)
    {
        return Ok(None);
    }
    Ok(Some(found))
}

/// Whether `record`, of a result of `call` on the graph of `file`, names the column that a
/// run of `call` weighs the pairs by, if it weighs them by one.
fn names_what_it_read<S: ByteSource>(
    file: &Container<S>,
    call: &Call,
    directed: bool,
    record: &Provenance,
) -> Result<bool, ContainerError> {
    let read = weights::input(file, call, directed)?;
    Ok(read.is_none_or(|column| record.inputs.iter().any(|i| i.name == column)))
}

/// Whether `record`, of a result in `file`, a graph that is `directed` or not, is of a build
/// that did not read the number of rows summed into each pair, which this one weighs the
/// pairs by: [`stored`] does not serve the result.
///
/// # Errors
///
/// [`ContainerError::Read`] when the source fails.
pub fn lacks_counts<S: ByteSource>(
    file: &Container<S>,
    directed: bool,
    record: &Provenance,
) -> Result<bool, ContainerError> {
    match recorded_call(record) {
        Some(call) => Ok(!names_what_it_read(file, &call, directed, record)?),
        None => Ok(false),
    }
}

/// Adds `table` to `writer` as the result of `call` on the graph `graph` it was computed
/// on, a graph that is `directed` or not, with `about` for the engine and the times, the
/// columns that it read as its inputs ([`Table::inputs`]), and the facts of `table`;
/// [`Writer::commit`] makes it stored. It is keyed as [`stored`] finds it. The validity
/// bitmap of one batch of a nullable column is held in `memory`.
///
/// # Errors
///
/// [`RunError::Stored`] with [`ContainerError::InvalidResult`] when `table` has another
/// schema than the one the file keeps for `call`, or when the writer's file holds
/// another graph than `graph` or other values of a column that `table` read (it was
/// replaced during the run), or `table` read a column without a digest, and the other
/// errors of [`Writer::begin_result`] and [`Writer::result_column`]; [`RunError::Kernel`]
/// when the bitmap does not fit `memory`.
pub fn store<K: ByteSink>(
    writer: &mut Writer<K>,
    call: &Call,
    (graph, directed): (GraphIdentity, bool),
    about: &Provenance,
    table: &Table,
    memory: &Memory,
) -> Result<(), RunError> {
    if *table.schema() != kept_schema(call, directed) {
        return Err(RunError::Stored(ContainerError::InvalidResult(
            "a result of another schema than the one its file keeps",
        )));
    }
    let key = key(call, graph, directed)?;
    let mut about = about.clone();
    about.parameters.extend(
        table
            .record()
            .into_iter()
            .map(|(k, v)| (format!("{FACTS}{k}"), v)),
    );
    for (column, digest) in &table.inputs {
        let digest = digest.ok_or(ContainerError::InvalidResult(
            "a result of a column without a digest",
        ))?;
        about.inputs.push(digest.input(column));
    }
    writer.begin_result(&key, &about)?;
    for (spec, column, valid) in table.columns() {
        let rows = column.len();
        match column {
            Column::Node(v) | Column::U32(v) => {
                write_column(writer, &key, spec, rows, valid, memory, |r| {
                    pieces(v, r).into_iter().map(Values::U32).collect()
                })
            }
            Column::U64(v) => write_column(writer, &key, spec, rows, valid, memory, |r| {
                pieces(v, r).into_iter().map(Values::U64).collect()
            }),
            Column::I64(v) => write_column(writer, &key, spec, rows, valid, memory, |r| {
                pieces(v, r).into_iter().map(Values::I64).collect()
            }),
            Column::F32(v) => write_column(writer, &key, spec, rows, valid, memory, |r| {
                pieces(v, r).into_iter().map(Values::F32).collect()
            }),
            Column::F64(v) => write_column(writer, &key, spec, rows, valid, memory, |r| {
                pieces(v, r).into_iter().map(Values::F64).collect()
            }),
            Column::Bool(v) => write_column(writer, &key, spec, rows, valid, memory, |r| {
                pieces(v, r).into_iter().map(Values::Bool).collect()
            }),
        }?;
    }
    Ok(())
}

/// The pieces of `values` that hold rows `range`, in order.
fn pieces<T>(values: &NodeArray<T>, range: std::ops::Range<usize>) -> Vec<&[T]> {
    let mut at = 0;
    let mut out = Vec::new();
    for segment in values.segments() {
        let (start, end) = (at, at + segment.len());
        at = end;
        let (from, to) = (range.start.max(start), range.end.min(end));
        if from < to {
            out.push(&segment[from - start..to - start]);
        }
    }
    out
}

/// Writes column `spec` of `rows` rows, the values of each batch's rows given by
/// `values`, as column of the result of `key`, batch by batch, with the validity of a
/// nullable column.
fn write_column<'v, K: ByteSink>(
    writer: &mut Writer<K>,
    key: &ResultKey,
    spec: &ColumnSpec,
    rows: usize,
    valid: Option<&Validity>,
    memory: &Memory,
    values: impl Fn(std::ops::Range<usize>) -> Vec<Values<'v>>,
) -> Result<(), RunError> {
    let stored = StoredSpec {
        nullable: spec.nullable,
        ..StoredSpec::new(spec.name, stored_type(spec.ty), rows as u64)
    };
    let per = usize::try_from(stored.batch_rows)
        .unwrap_or(usize::MAX)
        .min(rows);
    let mut bitmap = NodeArray::try_from_fn(
        memory,
        "a validity bitmap",
        if valid.is_some() { per.div_ceil(8) } else { 0 },
        |_| 0u8,
    )?;
    let bitmap = bitmap
        .as_mut_slice()
        .ok_or(Error::Invalid("a bitmap of more than one segment"))?;
    let mut column = writer.result_column(key, &stored)?;
    let mut start = 0;
    while start < rows {
        let end = rows.min(start + per);
        let nulls = valid.is_some_and(|v| (start..end).any(|i| !v.get(i)));
        if let (true, Some(v)) = (nulls, valid) {
            bitmap.fill(0);
            for i in (start..end).filter(|&i| v.get(i)) {
                bitmap[(i - start) / 8] |= 1 << ((i - start) % 8);
            }
        }
        let validity = [Bits {
            bytes: bitmap,
            offset: 0,
            len: (end - start) as u64,
        }];
        column.write_batch(&values(start..end), if nulls { &validity } else { &[] })?;
        start = end;
    }
    column.finish()?;
    Ok(())
}

/// What the executor measured of a run, as `meta.run` of a result holds it: its absent
/// facts left out, with the error of the memory estimate (`docs/ux-contract.md` P-9),
/// the read rate and the compute per byte (P-20).
pub fn run_json(run: &RunFacts) -> Value {
    let mut out = serde_json::Map::new();
    let mut put = |k: &str, v: Option<Value>| {
        if let Some(v) = v {
            out.insert(k.to_owned(), v);
        }
    };
    put("regime", run.regime.map(|r| regime_name(r).into()));
    put("read_mode", run.read_mode.map(|m| m.name().into()));
    put("resident_share", run.resident_share.map(Value::from));
    put("threads", run.threads.map(Value::from));
    let reserved: serde_json::Map<String, Value> = run
        .reserved
        .iter()
        .map(|(p, b)| (p.clone(), (*b).into()))
        .collect();
    put(
        "reserved_bytes",
        (!run.reserved.is_empty()).then(|| reserved.into()),
    );
    put("estimate_bytes", run.estimate.map(Value::from));
    put("peak_memory_bytes", run.peak.map(Value::from));
    put("untracked_peak_bytes", run.untracked.map(Value::from));
    if let (Some(estimate), Some(peak)) = (run.estimate, run.peak) {
        let absolute = i64::try_from(i128::from(estimate) - i128::from(peak)).ok();
        put(
            "estimate_error",
            Some(json!({"relative": run.estimate_error(), "absolute": absolute})),
        );
    }
    put("passes_counted", run.passes_counted.map(Value::from));
    put("passes", run.passes.map(Value::from));
    put("bytes_read", run.bytes_read.map(Value::from));
    put("read_ns", run.read_ns.map(Value::from));
    put("read_bytes_per_second", run.read_rate().map(Value::from));
    put(
        "compute_seconds_per_gb",
        run.compute_per_gb().map(Value::from),
    );
    put("fixed_ns", run.fixed_ns.map(Value::from));
    let adaptations: Vec<Value> = run
        .adaptations
        .iter()
        .map(|a| json!({"pass": a.pass, "what": a.what, "why": a.why}))
        .collect();
    put(
        "adaptations",
        (!run.adaptations.is_empty()).then(|| adaptations.into()),
    );
    put("wall_ns", run.wall_ns.map(Value::from));
    put("cpu_ns", run.cpu_ns.map(Value::from));
    Value::Object(out)
}
