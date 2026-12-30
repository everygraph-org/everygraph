// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Operations by name (`run`): a result has the schema its entry declares before the
//! run; it is stored under the graph it was computed on, with the facts of its run, and
//! served only under its own operation and version, with one value per node.

#![forbid(unsafe_code)]

use std::sync::Arc;

use everygraph_core::{Budget, Memory, MemorySource, NodeArray};
use everygraph_engine::call;
use everygraph_engine::run::{
    Call, Column, KernelInput, Output, RunError, Table, Validity, key, run, store, stored,
};
use everygraph_fixtures::file;
use everygraph_format::adjacency::encode;
use everygraph_format::columns::{Bits, ColumnSpec as StoredSpec, ColumnType as StoredType};
use everygraph_format::container::{Container, ContainerError, Kind, Provenance, Writer};
use everygraph_format::identity;
use everygraph_format::verify::{Depth, verify};
use everygraph_kernels::edge_map::{EdgeMap, Error, Raw, Settings, Source};
use everygraph_kernels::operation::{
    Args, Category, Entry, Kernel, NodeList, Regime, Returns, Shape, Value, Work,
};
use everygraph_kernels::result::{
    ColumnSpec, Domain, Fact, First, RUN_FACTS, ResultColumnType, RunFacts, Schema, is_valid,
};

fn values(table: &Table) -> &[u32] {
    match table.columns().next().unwrap().1 {
        Column::U32(values) => values.as_slice().unwrap(),
        other => panic!("{other:?}"),
    }
}

/// The result of `call` on the undirected lists `csr` of `n` nodes.
fn computed(call: &Call, csr: &Raw<'_>, n: u32) -> Result<Table, RunError> {
    let memory = Memory::unlimited();
    let output = EdgeMap::with(csr, &memory, Settings::default(), |plan| {
        run(call, &KernelInput::out(&plan, false), &memory)
    })?;
    Ok(Table::new(call.result(Shape::default()), output, n)?)
}

/// Every operation declares what a person sees first of its result: by a column that the
/// result has, of values that have an order or of group numbers, whatever its parameters and
/// its graph. Rows that stay in their order may be by a node.
#[test]
fn every_operation_declares_its_first_rows() {
    let lists = [(false, false), (true, false), (true, true)];
    let shapes = [false, true].map(|repeats| {
        lists.map(|(directed, in_lists)| Shape {
            directed,
            in_lists,
            repeats,
            weight: repeats,
            time: repeats,
        })
    });
    let entries = everygraph_engine::operations().into_iter();
    for entry in entries.chain(everygraph_engine::queries()) {
        for call in entry.variants(0) {
            for shape in shapes.as_flattened() {
                let schema = call.result(*shape);
                let what = format!("{} {:?} {shape:?}", call.name(), entry.flag);
                let column = schema.first.column();
                let spec = schema.columns.iter().find(|c| c.name == column);
                let spec = spec.unwrap_or_else(|| panic!("{what}: no column {column}"));
                match schema.first {
                    First::Groups(_) => assert_eq!(spec.ty, ResultColumnType::U32, "{what}"),
                    First::Order(_) => {}
                    _ => assert_ne!(spec.ty, ResultColumnType::Node, "{what}"),
                }
            }
        }
    }
}

#[test]
fn a_result_of_one_graph_is_not_stored_in_another() {
    let (offsets, targets) = ([0, 1, 2], [1, 0]);
    let csr = Raw::new(&offsets, &targets).unwrap();
    let memory = Memory::unlimited();
    let kcore = call("kcore", []).unwrap();
    let output = computed(&kcore, &csr, 2).unwrap();
    let graph = file::undirected(&[0, 1, 2], &[1, 0])
        .graph_identity()
        .unwrap();
    // The file was replaced while the run computed: it now holds another graph.
    let mut replaced = file::undirected(&[0, 1, 2], &[1, 1]);
    let refused = store(
        &mut replaced,
        &kcore,
        (graph, false),
        &Provenance::default(),
        &output,
        &memory,
    );
    assert!(
        matches!(
            refused,
            Err(RunError::Stored(ContainerError::InvalidResult(_)))
        ),
        "{refused:?}"
    );
}

#[test]
fn a_stored_result_is_found_under_its_own_operation_only() {
    // The triangle 0 1 2 and the edge 2 3, as symmetric lists.
    let (offsets, targets) = ([0, 2, 4, 7, 8], [1, 2, 0, 2, 0, 1, 3, 2]);
    let csr = Raw::new(&offsets, &targets).unwrap();
    let memory = Memory::unlimited();
    let kcore = call("kcore", []).unwrap();
    let output = computed(&kcore, &csr, 4).unwrap();
    assert_eq!(values(&output), [2, 2, 2, 1]);

    let mut writer = Writer::create(MemorySource::new(Vec::new())).unwrap();
    let graph = writer.graph_identity().unwrap();
    store(
        &mut writer,
        &kcore,
        (graph, false),
        &Provenance::default(),
        &output,
        &memory,
    )
    .unwrap();
    writer.commit().unwrap();
    let file = Container::open(writer.into_sink()).unwrap();
    // A result is served only with one value per node.
    assert!(stored(&file, &kcore, false, 5, &memory).unwrap().is_none());
    let found = stored(&file, &kcore, false, 4, &memory).unwrap().unwrap();
    assert_eq!(found.columns().next().unwrap().0.name, "core");
    assert_eq!(values(&found), [2, 2, 2, 1]);
    for other in [
        call("components", []).unwrap(),
        call("bfs", [("source", Value::Node(0))]).unwrap(),
    ] {
        assert!(stored(&file, &other, false, 4, &memory).unwrap().is_none());
    }
    let damped = |damping, weight| {
        let given = [
            ("damping", Value::Real(damping)),
            ("weight", Value::Choice(weight)),
        ];
        call("pagerank", given).unwrap()
    };
    let graph = file.graph_identity().unwrap();
    let key = |c: everygraph_engine::run::Call| key(&c, graph, false).unwrap();
    assert_ne!(key(damped(0.85, "pairs")), key(damped(0.5, "pairs")));
    // Counted edges give other ranks.
    assert_ne!(key(damped(0.85, "edges")), key(damped(0.85, "pairs")));
    // Strong components are an entry of their own, which their flag reaches.
    let strong = call("components", [("strong", Value::Bool(true))]).unwrap();
    let weak = call("components", [("strong", Value::Bool(false))]).unwrap();
    assert_eq!(key(weak), key(call("components", []).unwrap()));
    assert_ne!(key(strong), key(call("components", []).unwrap()));
    // A call that gives up the same bits for speed is keyed so, in the key's own field.
    let mode = |deterministic| {
        let c = call(
            "communities",
            [("deterministic", Value::Bool(deterministic))],
        )
        .unwrap();
        assert_eq!(c.deterministic(), deterministic);
        key(c)
    };
    let (repeatable, fast) = (mode(true), mode(false));
    assert_ne!(repeatable, fast);
    assert_eq!(
        repeatable
            .parameters()
            .get("deterministic")
            .map(String::as_str),
        Some("true")
    );
    assert_eq!(
        fast.parameters().get("deterministic").map(String::as_str),
        Some("false")
    );
    // Two seed sets of one length have two keys; one set has one.
    let nodes = |ids: &[u32]| {
        Value::Nodes(NodeList::new(ids.iter().copied(), &Memory::unlimited()).unwrap())
    };
    let personal = |seeds: &[u32]| {
        let c = call("pagerank", [("personalize", nodes(seeds))]).unwrap();
        key(c)
    };
    assert_ne!(personal(&[0, 1]), personal(&[0, 2]));
    assert_eq!(personal(&[0, 2]), personal(&[0, 2]));
    // One table per seed set, and what a pass over the lists gives again: never kept.
    let seeds = call("pagerank", [("personalize", nodes(&[1]))]).unwrap();
    let kept = |c: &everygraph_engine::run::Call, directed| {
        c.result(Shape {
            directed,
            in_lists: directed,
            ..Shape::default()
        })
        .stored
    };
    assert!(!kept(&seeds, false) && kept(&damped(0.85, "pairs"), true));
    let degrees = call("degrees", []).unwrap();
    assert!(!kept(&degrees, false) && !kept(&degrees, true));
    // The nodes that select the rows of a result do not change what is computed.
    let some = call("degrees", [("nodes", nodes(&[2, 0]))]).unwrap();
    assert_eq!(some.entry().rows, Some("nodes"));
    assert_eq!(key(some), key(degrees));
}

/// A value outside its parameter's range is refused when the call is made, before any
/// plan or run, with a message that names the range.
#[test]
fn a_value_outside_its_range_is_refused_with_the_range() {
    let refused = |name, given: Vec<(&str, Value)>| match call(name, given) {
        Err(everygraph_engine::CallError::Args(e)) => e.to_string(),
        other => panic!("{other:?}"),
    };
    assert_eq!(
        refused("pagerank", vec![("damping", Value::Real(1.5))]),
        "damping must be between 0 and 1, not 1.5"
    );
    assert_eq!(
        refused("pagerank", vec![("tol", Value::Real(f64::NAN))]),
        "tol must be at least 0, not NaN"
    );
    assert_eq!(
        refused("communities", vec![("iterations", Value::Count(0))]),
        "iterations must be at least 1, not 0"
    );
    assert!(call("pagerank", [("damping", Value::Real(1.0))]).is_ok());
    assert!(call("components", [("strong", Value::Count(1))]).is_err());
}

/// For every entry, the schema it declares before the run is the schema of its result:
/// the same columns, of the same types, in the same order, one row per node; facts of
/// the declared types under names the executor's facts do not take. Each column and fact
/// has a doc line. On the lists of a path, a star and a triangle, undirected, and on
/// directed lists with their in-lists.
#[test]
fn the_schema_before_the_run_is_the_schema_of_the_result() {
    let graphs: [(&[u64], &[u32]); 3] = [
        (&[0, 1, 3, 5, 6], &[1, 0, 2, 1, 3, 2]),
        (&[0, 3, 4, 5, 6], &[1, 2, 3, 0, 0, 0]),
        (&[0, 2, 4, 6], &[1, 2, 0, 2, 0, 1]),
    ];
    // A directed cycle 0 → 1 → 2 → 0 and 2 → 3, and its in-lists.
    let out: (&[u64], &[u32]) = (&[0, 1, 2, 4, 4], &[1, 2, 0, 3]);
    let inn: (&[u64], &[u32]) = (&[0, 1, 2, 3, 4], &[2, 0, 1, 2]);
    let memory = Memory::unlimited();
    let mut checked = 0;
    for entry in everygraph_engine::operations() {
        let schema = entry
            .variants(0)
            .into_iter()
            .map(|c| c.result(Shape::default()));
        for s in schema {
            assert!(
                s.columns.iter().all(|c| !c.doc.is_empty()),
                "{}",
                entry.name
            );
            assert!(s.facts.iter().all(|f| !f.doc.is_empty()), "{}", entry.name);
            assert!(
                s.facts.iter().all(|f| !RUN_FACTS.contains(&f.name)),
                "{}: a fact under a name of the executor's",
                entry.name
            );
            assert!(s.domain != Domain::Nodes || s.columns.iter().all(|c| !c.group));
        }
        for call in entry.variants(0) {
            for (offsets, targets) in graphs {
                let csr = Raw::new(offsets, targets).unwrap();
                let n = u32::try_from(offsets.len() - 1).unwrap();
                match computed(&call, &csr, n) {
                    Ok(table) => {
                        assert_eq!(table.rows(), n as usize, "{}", call.name());
                        checked += 1;
                    }
                    Err(RunError::Unsupported(_)) => {}
                    Err(e) => panic!("{} {:?}: {e}", call.name(), call.parameters()),
                }
            }
            let (o, i) = (
                Raw::new(out.0, out.1).unwrap(),
                Raw::new(inn.0, inn.1).unwrap(),
            );
            let result = EdgeMap::with_pair(&o, &i, &memory, Settings::default(), |o, i| {
                let lanes = KernelInput {
                    inn: Some(&i),
                    ..KernelInput::out(&o, true)
                };
                run(&call, &lanes, &memory)
            })
            .unwrap();
            let shape = Shape {
                directed: true,
                in_lists: true,
                ..Shape::default()
            };
            match result {
                // The projection's degrees are the executor's column.
                Ok(output)
                    if !call
                        .needs(true)
                        .unwrap()
                        .reads(everygraph_kernels::operation::Representation::Degrees) =>
                {
                    Table::new(call.result(shape), output, 4)
                        .unwrap_or_else(|e| panic!("{} directed: {e}", call.name()));
                    checked += 1;
                }
                Ok(_) | Err(RunError::Unsupported(_)) => {}
                Err(e) => panic!("{} directed: {e}", call.name()),
            }
        }
    }
    assert!(checked > 20, "{checked}");
}

/// A result stored and read back has the same columns, the same facts of its kernel and
/// the same facts of its run, P-9's error among them; `verify --deep` accepts the file.
/// A nullable column keeps its nulls.
#[test]
fn a_stored_result_reads_back_with_the_facts_of_its_run() {
    let (offsets, targets) = ([0_u64, 2, 4, 7, 8, 8], [1_u32, 2, 0, 2, 0, 1, 3, 2]);
    let csr = Raw::new(&offsets, &targets).unwrap();
    let memory = Memory::unlimited();
    let pagerank = call("pagerank", []).unwrap();
    let mut table = computed(&pagerank, &csr, 5).unwrap();
    assert!(matches!(table.fact("iterations"), Some(Fact::Count(i)) if i > 0));
    assert_eq!(table.fact("converged"), Some(Fact::Bool(true)));
    table.run = RunFacts {
        regime: Some(Regime::Mapped),
        threads: Some(3),
        estimate: Some(1000),
        peak: Some(800),
        reserved: vec![("a, b".into(), 7), ("ranks".into(), 600)],
        wall_ns: Some(12_345),
        adaptations: vec![everygraph_kernels::result::Adaptation {
            pass: 2,
            what: "regime mapped".into(),
            why: "resident".into(),
        }],
        passes: Some(14),
        bytes_read: Some(130_000),
        read_ns: Some(68_000),
        fixed_ns: Some(1_234),
        cpu_ns: Some(52_000),
        ..RunFacts::default()
    };
    assert_eq!(table.run.estimate_error(), Some(-0.25));
    let mut w = file::undirected(&offsets, &targets);
    let graph = w.graph_identity().unwrap();
    store(
        &mut w,
        &pagerank,
        (graph, false),
        &Provenance::default(),
        &table,
        &memory,
    )
    .unwrap();
    // A search's columns are nullable: an isolated node has no distance and no parent.
    let bfs = call("bfs", [("source", Value::Node(0))]).unwrap();
    let search = computed(&bfs, &csr, 5).unwrap();
    store(
        &mut w,
        &bfs,
        (graph, false),
        &Provenance::default(),
        &search,
        &memory,
    )
    .unwrap();
    w.commit().unwrap();
    let source = w.into_sink();
    let report = verify(&source, Depth::Deep, &memory).unwrap();
    assert!(report.is_intact(), "{:?}", report.problems);
    let file = Container::open(&source).unwrap();
    let back = stored(&file, &pagerank, false, 5, &memory)
        .unwrap()
        .unwrap();
    assert_eq!(back.record(), table.record());
    assert_eq!(back.run, table.run);
    let kept = everygraph_engine::run::kept(&file, &pagerank, false, 5).unwrap();
    assert_eq!(kept, Some(table.run.clone()));
    let ranks = |t: &Table| match t.columns().next().unwrap().1 {
        Column::F64(v) => v.iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
        other => panic!("{other:?}"),
    };
    assert_eq!(ranks(&back), ranks(&table));
    // bfs is not kept, so the engine never serves it; its stored form keeps the nulls.
    assert!(stored(&file, &bfs, false, 5, &memory).unwrap().is_none());
    let found = file
        .find_columns(&everygraph_engine::run::key(&bfs, graph, false).unwrap())
        .unwrap()
        .unwrap();
    let parent = found.column("parent").unwrap();
    let parent = parent.open().unwrap();
    let mut valid = [false; 5];
    parent.read_valid(0, &mut valid).unwrap();
    assert_eq!(valid, [false, true, true, true, false]);
}

/// Each operation's version is in its key: a new version of one operation does not find
/// its old results, and leaves the results of the others served.
#[test]
fn a_new_version_of_one_operation_leaves_the_others_served() {
    let (offsets, targets) = ([0_u64, 2, 4, 6], [1_u32, 2, 0, 2, 0, 1]);
    let csr = Raw::new(&offsets, &targets).unwrap();
    let memory = Memory::unlimited();
    let (pagerank, kcore) = (call("pagerank", []).unwrap(), call("kcore", []).unwrap());
    let mut w = file::undirected(&offsets, &targets);
    let graph = w.graph_identity().unwrap();
    for op in [&pagerank, &kcore] {
        let table = computed(op, &csr, 3).unwrap();
        store(
            &mut w,
            op,
            (graph, false),
            &Provenance::default(),
            &table,
            &memory,
        )
        .unwrap();
    }
    w.commit().unwrap();
    let file = Container::open(w.into_sink()).unwrap();
    let next: &'static Entry = Box::leak(Box::new(Entry {
        version: pagerank.entry().version + 1,
        ..*pagerank.entry()
    }));
    let upgraded = next.call([]).unwrap();
    assert!(
        stored(&file, &upgraded, false, 3, &memory)
            .unwrap()
            .is_none()
    );
    assert!(
        stored(&file, &pagerank, false, 3, &memory)
            .unwrap()
            .is_some()
    );
    assert!(stored(&file, &kcore, false, 3, &memory).unwrap().is_some());
}

/// A stored toy with a nullable column of every kind a null can hide in: a flag, a real
/// that is NaN where it holds a value, a count that is `u64::MAX`, a node, and a node in
/// no row.
static MIXED: Entry = Entry::new(
    "mixed",
    Category::Structure,
    "nullable columns",
    Returns::Fixed(Schema::nodes(
        &[
            ColumnSpec::new("flag", ResultColumnType::Bool, "a flag").nullable(),
            ColumnSpec::new("real", ResultColumnType::F64, "a real").nullable(),
            ColumnSpec::new("count", ResultColumnType::U64, "a count").nullable(),
            ColumnSpec::new("node", ResultColumnType::Node, "a node").nullable(),
            ColumnSpec::new("none", ResultColumnType::Node, "no node").nullable(),
        ],
        First::Highest("count"),
    )),
    |_, _| Work::one("mix", Vec::new(), 0, Vec::new()),
    &Mixed,
);

struct Mixed;

impl Kernel for Mixed {
    fn run<S: Source>(
        &self,
        _: &Args,
        lanes: &KernelInput<'_, '_, '_, S>,
        memory: &Memory,
    ) -> Result<Output, Error> {
        let n = lanes.out.nodes() as usize;
        let valid = |skip: usize| Validity::from_fn(memory, n, move |i| i % 4 != skip);
        Ok(Output::columns(vec![
            (
                "flag",
                Column::Bool(NodeArray::try_from_fn(memory, "toy", n, |i| i % 2 == 0)?),
            ),
            (
                "real",
                Column::F64(NodeArray::try_from_fn(memory, "toy", n, |i| {
                    if i == 0 { f64::NAN } else { 1.5 * i as f64 }
                })?),
            ),
            (
                "count",
                Column::U64(NodeArray::try_from_fn(memory, "toy", n, |i| {
                    u64::MAX - i as u64
                })?),
            ),
            (
                "node",
                Column::Node(NodeArray::try_from_fn(memory, "toy", n, |i| {
                    u32::try_from((i + 1) % n).unwrap()
                })?),
            ),
            (
                "none",
                Column::Node(NodeArray::try_from_fn(memory, "toy", n, |_| 0)?),
            ),
        ])
        .with_valid(vec![
            ("flag", valid(1)?),
            ("real", valid(2)?),
            ("count", valid(3)?),
            ("node", valid(0)?),
            ("none", Validity::from_fn(memory, n, |_| false)?),
        ]))
    }
}

/// A column's rows as text, `-` for a null: what a round trip must keep.
fn rows_of(table: &Table) -> Vec<Vec<String>> {
    table
        .columns()
        .map(|(_, c, v)| {
            (0..c.len())
                .map(|i| match c {
                    _ if !is_valid(v, i) => "-".to_owned(),
                    Column::Bool(x) => x[i].to_string(),
                    Column::F64(x) => format!("{:x}", x[i].to_bits()),
                    other => other.integer(i, v).unwrap().to_string(),
                })
                .collect()
        })
        .collect()
}

/// Nulls are bits of a validity, never values: a NaN, the largest `u64` and node 0 that
/// hold a value read back as values, and a nullable `bool` keeps its nulls. A column of
/// node ids written as `uint64` by another writer reads as node ids, unless a node is past
/// the graph's or a column lost its nulls.
#[test]
fn nulls_are_a_validity_in_memory_and_on_disk() {
    let (offsets, targets) = (
        [0_u64, 1, 3, 5, 7, 9, 10],
        [1_u32, 0, 2, 1, 3, 2, 4, 3, 5, 4],
    );
    let csr = Raw::new(&offsets, &targets).unwrap();
    let memory = Memory::unlimited();
    let mixed = MIXED.call([]).unwrap();
    let table = computed(&mixed, &csr, 6).unwrap();
    let expected = rows_of(&table);
    assert_eq!(
        expected[1][0],
        format!("{:x}", f64::NAN.to_bits()),
        "a NaN is a value"
    );
    assert_eq!(expected[2][0], u64::MAX.to_string());
    let mut w = file::undirected(&offsets, &targets);
    let graph = w.graph_identity().unwrap();
    store(
        &mut w,
        &mixed,
        (graph, false),
        &Provenance::default(),
        &table,
        &memory,
    )
    .unwrap();
    w.commit().unwrap();
    let source = w.into_sink();
    assert!(verify(&source, Depth::Deep, &memory).unwrap().is_intact());
    let file = Container::open(&source).unwrap();
    let back = stored(&file, &mixed, false, 6, &memory).unwrap().unwrap();
    assert_eq!(rows_of(&back), expected);

    assert_eq!(
        written_wide(&source, &mixed, &table, (0, true), &memory).unwrap(),
        expected
    );
    // A node past the graph's, or columns that lose their nulls, are not the result its
    // key describes.
    for (shift, nullable) in [(6, true), (0, false)] {
        let unlike = written_wide(&source, &mixed, &table, (shift, nullable), &memory);
        assert!(
            matches!(
                unlike,
                Err(RunError::Stored(ContainerError::InvalidResult(_)))
            ),
            "{shift} {nullable}: {unlike:?}"
        );
    }

    // More rows than one read of a validity or of wide ids: a column all null keeps its
    // nulls, and wide ids hold no more than the plan of a kept result counts, 4 bytes each.
    let n = 5_000;
    let offsets: Vec<u64> = std::iter::repeat_n(0, n as usize + 1).collect();
    let targets = Vec::<u32>::new();
    let csr = Raw::new(&offsets, &targets).unwrap();
    let table = computed(&mixed, &csr, n).unwrap();
    let expected = rows_of(&table);
    let nulls = |column: &[String]| column.iter().filter(|v| *v == "-").count();
    assert_eq!((nulls(&expected[3]), nulls(&expected[4])), (1_250, 5_000));
    let mut w = file::undirected(&offsets, &targets);
    let graph = w.graph_identity().unwrap();
    store(
        &mut w,
        &mixed,
        (graph, false),
        &Provenance::default(),
        &table,
        &memory,
    )
    .unwrap();
    w.commit().unwrap();
    let source = w.into_sink();
    let file = Container::open(&source).unwrap();
    let back = stored(&file, &mixed, false, n, &memory).unwrap().unwrap();
    assert_eq!(rows_of(&back), expected);
    let counted = mixed.result(Shape::default());
    let budget = Arc::new(Budget::new(counted.bytes(n)));
    let memory = Memory::from(budget);
    let wide = written_wide(&source, &mixed, &table, (0, true), &memory).unwrap();
    assert_eq!(wide, expected);
}

/// The rows of `table`, the result of `mixed` that the graph file `source` keeps, once
/// another writer wrote them there: the node ids as `uint64`, each `shift` past its own, and
/// each column `nullable` or not. They are read within `memory`.
fn written_wide(
    source: &MemorySource<Vec<u8>>,
    mixed: &Call,
    table: &Table,
    (shift, nullable): (u64, bool),
    memory: &Memory,
) -> Result<Vec<Vec<String>>, RunError> {
    let mut w = Writer::update(source.clone()).unwrap();
    let key = key(mixed, w.graph_identity().unwrap(), false).unwrap();
    w.begin_result(&key, &Provenance::default()).unwrap();
    let rows = table.rows();
    for (spec, column, valid) in table.columns() {
        let ty = match column {
            Column::Bool(_) => StoredType::Bool,
            Column::F64(_) => StoredType::Float64,
            _ => StoredType::UInt64,
        };
        let stored = StoredSpec {
            nullable,
            ..StoredSpec::new(spec.name, ty, rows as u64)
        };
        let bit = |i: usize| u8::from(i < rows && is_valid(valid, i)) << (i % 8);
        let bitmap: Vec<u8> = (0..rows.div_ceil(8))
            .map(|byte| (8 * byte..8 * byte + 8).map(bit).sum())
            .collect();
        let bits = [Bits {
            bytes: &bitmap,
            offset: 0,
            len: rows as u64,
        }];
        let bits = if nullable { &bits[..] } else { &[] };
        let mut c = w.result_column(&key, &stored).unwrap();
        match column {
            Column::Bool(x) => c.write_batch(&[x.as_slice().unwrap().into()], bits),
            Column::F64(x) => c.write_batch(&[x.as_slice().unwrap().into()], bits),
            Column::U64(x) => c.write_batch(&[x.as_slice().unwrap().into()], bits),
            Column::Node(x) => {
                let wide: Vec<u64> = x.iter().map(|&v| u64::from(v) + shift).collect();
                c.write_batch(&[wide[..].into()], bits)
            }
            other => panic!("{other:?}"),
        }
        .unwrap();
        c.finish().unwrap();
    }
    w.commit().unwrap();
    let file = Container::open(w.into_sink()).unwrap();
    let nodes = u32::try_from(rows).unwrap();
    stored(&file, mixed, false, nodes, memory).map(|t| rows_of(&t.unwrap()))
}

/// What a run measured, as `meta.run` holds it: absent facts are left out, and the
/// error of the estimate is its excess over the peak, relative and in bytes.
#[test]
fn the_facts_of_a_run_leave_out_what_was_not_measured() {
    use everygraph_engine::run::run_json;
    use everygraph_kernels::result::Adaptation;
    assert_eq!(run_json(&RunFacts::default()), serde_json::json!({}));
    let run = RunFacts {
        regime: Some(Regime::Streamed),
        threads: Some(3),
        reserved: vec![("edges".into(), 40)],
        estimate: Some(100),
        peak: Some(130),
        adaptations: vec![Adaptation {
            pass: 1,
            what: "window".into(),
            why: "cache".into(),
        }],
        ..RunFacts::default()
    };
    assert_eq!(
        run_json(&run),
        serde_json::json!({
            "regime": "streamed",
            "threads": 3,
            "reserved_bytes": {"edges": 40},
            "estimate_bytes": 100,
            "peak_memory_bytes": 130,
            "estimate_error": {"relative": run.estimate_error(), "absolute": -30},
            "adaptations": [{"pass": 1, "what": "window", "why": "cache"}],
        })
    );
}

/// A result is stored under the key it is found by, whatever lists its run read: a
/// result whose schema is not the one the file keeps is refused, not stored unfindable.
#[test]
fn a_result_is_kept_under_the_key_it_is_found_by() {
    // A directed cycle 0 → 1 → 2 → 0 and 2 → 3, and its in-lists.
    let out: (&[u64], &[u32]) = (&[0, 1, 2, 4, 4], &[1, 2, 0, 3]);
    let inn: (&[u64], &[u32]) = (&[0, 1, 2, 3, 4], &[2, 0, 1, 2]);
    let (o, i) = (
        Raw::new(out.0, out.1).unwrap(),
        Raw::new(inn.0, inn.1).unwrap(),
    );
    let memory = Memory::unlimited();
    let e = encode(out.0, out.1).unwrap();
    let mut w = Writer::create(MemorySource::new(Vec::new())).unwrap();
    w.add_section(
        "adjacency.out.index",
        Kind::ADJACENCY_INDEX,
        e.index.as_bytes(),
        None,
    )
    .unwrap();
    w.add_section("adjacency.out.data", Kind::ADJACENCY_DATA, &e.data, None)
        .unwrap();
    let mut record = Provenance::default();
    record.parameters.insert("directed".into(), "true".into());
    identity::seal(&mut w, "p", record, true, &memory).unwrap();
    let graph = w.graph_identity().unwrap();
    for (name, stored_ok) in [("pagerank", true), ("degrees", false)] {
        let op = call(name, []).unwrap();
        let shape = Shape {
            directed: true,
            in_lists: true,
            ..Shape::default()
        };
        let output = EdgeMap::with_pair(&o, &i, &memory, Settings::default(), |o, i| {
            let lanes = KernelInput {
                inn: Some(&i),
                ..KernelInput::out(&o, true)
            };
            run(&op, &lanes, &memory)
        })
        .unwrap()
        .unwrap();
        let mut output = output;
        if name == "degrees" {
            // The projection's degrees, as the executor adds them.
            let n = NodeArray::try_from_fn(&memory, "t", 4, |_| 1_u32).unwrap();
            output.columns.push(("degree", Column::U32(n)));
        }
        let table = Table::new(op.result(shape), output, 4).unwrap();
        let kept = store(
            &mut w,
            &op,
            (graph, true),
            &Provenance::default(),
            &table,
            &memory,
        );
        assert_eq!(kept.is_ok(), stored_ok, "{name}: {kept:?}");
    }
    w.commit().unwrap();
    let file = Container::open(w.into_sink()).unwrap();
    let pagerank = call("pagerank", []).unwrap();
    assert!(
        stored(&file, &pagerank, true, 4, &memory)
            .unwrap()
            .is_some()
    );
}
