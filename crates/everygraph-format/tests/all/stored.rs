// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Results in their stored form (`docs/spec/eg-container.md` § 6, "The stored form of a
//! result"): every column type and domain round-trips with its nulls and the facts of
//! its run; the facts take no part in the look-up and no key parameter takes their
//! prefix; `verify --deep` accepts what the writer writes and finds a result unlike its
//! descriptor; a result of the form before (typed values, no parts) is listed and never
//! served.

#![forbid(unsafe_code)]
#![cfg(not(miri))]

use everygraph_core::{ByteSource, Memory, MemorySource, ReadError};
use everygraph_format::adjacency::lines::encode;
use everygraph_format::columns::{Bits, ColumnError, ColumnSpec, ColumnType, Values};
use everygraph_format::container::{
    Container, ContainerError, Domain, FACTS, Form, Input, Kind, Provenance, ResultKey, Role,
    SECTION_INPUT, Writer,
};
use everygraph_format::verify::{Depth, Report, verify};
use everygraph_oracle::rng::SplitMix64;

use crate::support;

type Mem = MemorySource<Vec<u8>>;

/// Nodes of [`graph`].
const N: u32 = 6;

/// An undirected graph of [`N`] nodes, a path, with the identity the build records.
fn graph() -> Writer<Mem> {
    let offsets = [0_u64, 1, 3, 5, 7, 9, 10];
    let targets = [1_u32, 0, 2, 1, 3, 2, 4, 3, 5, 4];
    let e = encode(&offsets, &targets).unwrap();
    let mut w = Writer::create(Mem::default()).unwrap();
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
    record.parameters.insert("directed".into(), "false".into());
    support::seal(&mut w, "provenance/ingest", record);
    w
}

/// One column's values, `None` for a null row.
#[derive(Clone, Debug, PartialEq)]
enum Data {
    U32(Vec<Option<u32>>),
    U64(Vec<Option<u64>>),
    I64(Vec<Option<i64>>),
    F32(Vec<Option<f32>>),
    F64(Vec<Option<f64>>),
    Bool(Vec<bool>),
}

impl Data {
    fn ty(&self) -> ColumnType {
        match self {
            Self::U32(_) => ColumnType::UInt32,
            Self::U64(_) => ColumnType::UInt64,
            Self::I64(_) => ColumnType::Int64,
            Self::F32(_) => ColumnType::Float32,
            Self::F64(_) => ColumnType::Float64,
            Self::Bool(_) => ColumnType::Bool,
        }
    }

    fn rows(&self) -> usize {
        match self {
            Self::U32(v) => v.len(),
            Self::U64(v) => v.len(),
            Self::I64(v) => v.len(),
            Self::F32(v) => v.len(),
            Self::F64(v) => v.len(),
            Self::Bool(v) => v.len(),
        }
    }

    fn valid(&self) -> Vec<bool> {
        match self {
            Self::U32(v) => v.iter().map(Option::is_some).collect(),
            Self::U64(v) => v.iter().map(Option::is_some).collect(),
            Self::I64(v) => v.iter().map(Option::is_some).collect(),
            Self::F32(v) => v.iter().map(Option::is_some).collect(),
            Self::F64(v) => v.iter().map(Option::is_some).collect(),
            Self::Bool(v) => vec![true; v.len()],
        }
    }
}

/// A column of a result: its name, role, whether nullable, and its data.
struct Col {
    name: &'static str,
    role: Role,
    nullable: bool,
    data: Data,
}

/// Writes the result of `key` with `columns` and the facts `facts`.
fn write(w: &mut Writer<Mem>, key: &ResultKey, columns: &[Col], facts: &[(&str, &str)]) {
    let mut about = Provenance {
        engine: "everygraph test".into(),
        ..Provenance::default()
    };
    for (k, v) in facts {
        about
            .parameters
            .insert(format!("{FACTS}{k}"), (*v).to_owned());
    }
    write_about(w, key, columns, &about);
}

/// Writes the result of `key` with `columns`, made as `about` says.
fn write_about(w: &mut Writer<Mem>, key: &ResultKey, columns: &[Col], about: &Provenance) {
    w.begin_result(key, about).unwrap();
    for c in columns {
        let spec = ColumnSpec {
            nullable: c.nullable,
            batch_rows: 4,
            ..ColumnSpec::new(c.name, c.data.ty(), c.data.rows() as u64)
        };
        let mut column = w.result_column(key, &spec).unwrap();
        let valid = c.data.valid();
        let rows = c.data.rows();
        for start in (0..rows).step_by(4) {
            let end = rows.min(start + 4);
            let bitmap: Vec<u8> = vec![
                valid[start..end]
                    .iter()
                    .enumerate()
                    .fold(0, |b, (i, &v)| b | (u8::from(v) << i)),
            ];
            let nulls = valid[start..end].iter().any(|v| !v);
            let bits = [Bits {
                bytes: &bitmap,
                offset: 0,
                len: (end - start) as u64,
            }];
            let validity: &[Bits<'_>] = if nulls { &bits } else { &[] };
            macro_rules! batch {
                ($v:expr) => {{
                    let values: Vec<_> = $v[start..end]
                        .iter()
                        .map(|x| x.unwrap_or_default())
                        .collect();
                    column
                        .write_batch(&[Values::from(&values[..])], validity)
                        .unwrap();
                }};
            }
            match &c.data {
                Data::U32(v) => batch!(v),
                Data::U64(v) => batch!(v),
                Data::I64(v) => batch!(v),
                Data::F32(v) => batch!(v),
                Data::F64(v) => batch!(v),
                Data::Bool(v) => column
                    .write_batch(&[Values::Bool(&v[start..end])], &[])
                    .unwrap(),
            }
        }
        column.finish().unwrap();
    }
}

/// The data of column `name` of the result of `key` in `file`, of the type of `like`.
fn read(file: &Container<&Mem>, key: &ResultKey, name: &str, like: &Data) -> Data {
    let found = file.find_columns(key).unwrap().unwrap();
    let column = found.column(name).unwrap();
    let rows = usize::try_from(column.layout().rows()).unwrap();
    let open = column.open().unwrap();
    let mut valid = vec![false; rows];
    open.read_valid(0, &mut valid).unwrap();
    macro_rules! values {
        ($t:ty, $variant:ident) => {{
            let mut out = vec![<$t>::default(); rows];
            // Read in two pieces, across a batch.
            let half = rows / 2;
            open.read(0, &mut out[..half]).unwrap();
            open.read(half as u64, &mut out[half..]).unwrap();
            Data::$variant(
                out.into_iter()
                    .zip(&valid)
                    .map(|(x, &v)| v.then_some(x))
                    .collect(),
            )
        }};
    }
    match like {
        Data::U32(_) => values!(u32, U32),
        Data::U64(_) => values!(u64, U64),
        Data::I64(_) => values!(i64, I64),
        Data::F32(_) => values!(f32, F32),
        Data::F64(_) => values!(f64, F64),
        Data::Bool(_) => {
            let mut out = vec![false; rows];
            open.read_bools(0, &mut out).unwrap();
            Data::Bool(out)
        }
    }
}

fn key(w: &Writer<Mem>, operation: &str) -> ResultKey {
    ResultKey::new(w.graph_identity().unwrap(), operation, 1, true).unwrap()
}

fn described(w: &Writer<Mem>, operation: &str, domain: Domain, columns: &[Col]) -> ResultKey {
    key(w, operation)
        .describe(domain, columns.iter().map(|c| (c.name, c.role)))
        .unwrap()
}

fn file_of(w: &Writer<Mem>) -> Container<Mem> {
    Container::open(Mem::new(w.sink().as_slice().unwrap().to_vec())).unwrap()
}

fn deep(source: &Mem) -> Report {
    verify(source, Depth::Deep, &Memory::unlimited()).unwrap()
}

/// Results of every domain, with a column of every type, nulls in the nullable ones, read
/// back value for value with their facts; the file verifies.
#[test]
fn every_column_type_and_domain_round_trips() {
    let mut rng = SplitMix64::new(7);
    let mut next = || rng.next_u64();
    fn maybe<T>(x: u64, v: T) -> Option<T> {
        (!x.is_multiple_of(3)).then_some(v)
    }
    let n = N as usize;
    let mut cases: Vec<(&str, Domain, Vec<Col>)> = Vec::new();
    // One row per node, a column of every type.
    let rows = n;
    let mut all = Vec::new();
    let r: Vec<u64> = (0..rows).map(|_| next()).collect();
    all.push(Col {
        name: "u32",
        role: Role::Value,
        nullable: true,
        data: Data::U32(
            r.iter()
                .map(|&x| maybe(x, x.to_le_bytes()[0].into()))
                .collect(),
        ),
    });
    all.push(Col {
        name: "u64",
        role: Role::Value,
        nullable: false,
        data: Data::U64(r.iter().map(|&x| Some(x)).collect()),
    });
    all.push(Col {
        name: "i64",
        role: Role::Value,
        nullable: true,
        data: Data::I64(r.iter().map(|&x| maybe(x >> 3, x.cast_signed())).collect()),
    });
    all.push(Col {
        name: "f32",
        role: Role::Value,
        nullable: true,
        data: Data::F32(
            r.iter()
                .map(|&x| maybe(x >> 5, (x >> 40) as f32 / 7.0))
                .collect(),
        ),
    });
    all.push(Col {
        name: "f64",
        role: Role::Value,
        nullable: false,
        data: Data::F64(r.iter().map(|&x| Some((x >> 11) as f64 * 1e-9)).collect()),
    });
    all.push(Col {
        name: "bool",
        role: Role::Value,
        nullable: false,
        data: Data::Bool(r.iter().map(|&x| x % 2 == 0).collect()),
    });
    all.push(Col {
        name: "parent",
        role: Role::Node,
        nullable: true,
        data: Data::U32((0..N).map(|v| (v > 0).then(|| v - 1)).collect()),
    });
    cases.push(("all", Domain::Nodes, all));
    // A k-hop from node 2: the nodes reached and their distance.
    cases.push((
        "khop",
        Domain::Rows,
        vec![
            Col {
                name: "node",
                role: Role::Node,
                nullable: false,
                data: Data::U32(vec![Some(2), Some(1), Some(3), Some(0), Some(4)]),
            },
            Col {
                name: "distance",
                role: Role::Value,
                nullable: false,
                data: Data::U32(vec![Some(0), Some(1), Some(1), Some(2), Some(2)]),
            },
        ],
    ));
    // A per-community table: a group per community, its nodes, a share per node.
    cases.push((
        "table",
        Domain::Rows,
        vec![
            Col {
                name: "community",
                role: Role::Group,
                nullable: false,
                data: Data::U32(vec![Some(0), Some(0), Some(0), Some(1), Some(1), Some(1)]),
            },
            Col {
                name: "node",
                role: Role::Node,
                nullable: false,
                data: Data::U32((0..N).map(Some).collect()),
            },
            Col {
                name: "share",
                role: Role::Value,
                nullable: true,
                data: Data::F64(vec![
                    Some(0.5),
                    None,
                    Some(0.25),
                    Some(1.0),
                    None,
                    Some(0.0),
                ]),
            },
        ],
    ));
    // Pairs: the edges of a spanning tree, with a weight.
    cases.push((
        "tree",
        Domain::Pairs,
        vec![
            Col {
                name: "source",
                role: Role::Node,
                nullable: false,
                data: Data::U32((0..N - 1).map(Some).collect()),
            },
            Col {
                name: "target",
                role: Role::Node,
                nullable: false,
                data: Data::U32((1..N).map(Some).collect()),
            },
            Col {
                name: "weight",
                role: Role::Value,
                nullable: false,
                data: Data::F64(vec![Some(1.0); n - 1]),
            },
        ],
    ));
    // Levels: the size of each level of a hierarchy.
    cases.push((
        "levels",
        Domain::Levels,
        vec![Col {
            name: "communities",
            role: Role::Value,
            nullable: false,
            data: Data::U64(vec![Some(6), Some(2), Some(1)]),
        }],
    ));
    // One row: scalars.
    cases.push((
        "one",
        Domain::One,
        vec![
            Col {
                name: "triangles",
                role: Role::Value,
                nullable: false,
                data: Data::U64(vec![Some(0)]),
            },
            Col {
                name: "modularity",
                role: Role::Value,
                nullable: false,
                data: Data::F64(vec![Some(-0.125)]),
            },
        ],
    ));
    let mut w = graph();
    let facts = [
        ("iterations", "38"),
        ("converged", "true"),
        ("memory.peak", "4096"),
    ];
    let keys: Vec<ResultKey> = cases
        .iter()
        .map(|(op, domain, cols)| {
            let k = described(&w, op, *domain, cols);
            write(&mut w, &k, cols, &facts);
            k
        })
        .collect();
    w.commit().unwrap();
    let source = w.into_sink();
    let report = deep(&source);
    assert!(report.is_intact(), "{:?}", report.problems);
    let file = Container::open(&source).unwrap();
    for ((op, domain, cols), key) in cases.iter().zip(&keys) {
        let found = file.find_columns(key).unwrap().unwrap();
        assert_eq!(found.descriptor().domain, *domain);
        assert_eq!(found.facts().collect::<Vec<_>>(), {
            let mut f = facts.to_vec();
            f.sort();
            f
        });
        for c in cols {
            assert_eq!(read(&file, key, c.name, &c.data), c.data, "{op} {}", c.name);
            assert_eq!(
                found.column(c.name).unwrap().layout().nullable(),
                c.nullable
            );
        }
    }
    let listed = file.results().unwrap();
    assert_eq!(listed.len(), cases.len());
    assert!(
        listed
            .iter()
            .all(|r| r.form == Form::Columns && r.of_this_graph)
    );
}

/// The facts of a run are stored beside the key: a record with facts is found by the
/// same key as one without, and no key parameter takes their prefix or the
/// descriptor's.
#[test]
fn facts_take_no_part_in_the_lookup() {
    let mut w = graph();
    let cols = [Col {
        name: "x",
        role: Role::Value,
        nullable: false,
        data: Data::U32((0..N).map(Some).collect()),
    }];
    let plain = described(&w, "op", Domain::Nodes, &cols);
    let with_facts = described(&w, "with", Domain::Nodes, &cols);
    write(&mut w, &plain, &cols, &[]);
    write(
        &mut w,
        &with_facts,
        &cols,
        &[("iterations", "3"), ("wall_ns", "9")],
    );
    w.commit().unwrap();
    assert!(file_of(&w).find_columns(&key(&w, "op")).is_err());
    let file = file_of(&w);
    assert!(file.find_columns(&plain).unwrap().is_some());
    let found = file.find_columns(&with_facts).unwrap().unwrap();
    assert_eq!(found.facts().count(), 2);
    assert_eq!(
        found.provenance().parameters.len(),
        with_facts.parameters().len() + 2
    );
    // The section name is the key's: the facts do not move it.
    assert_eq!(found.name(), with_facts.section_name().unwrap());
    for bad in ["run.iterations", "schema.domain", "schema.column.x"] {
        assert!(
            matches!(
                key(&w, "op").with(bad, "1"),
                Err(ContainerError::InvalidResult(_))
            ),
            "{bad}"
        );
    }
    assert!(
        plain
            .clone()
            .describe(Domain::One, [("y", Role::Value)])
            .is_err()
    );
    assert!(
        key(&w, "op")
            .describe(
                Domain::Nodes,
                [("x", Role::Value), ("a", Role::Value), ("x", Role::Node)]
            )
            .is_err()
    );
    assert!(
        key(&w, "op")
            .describe(Domain::Rows, [("x", Role::Value)])
            .is_err()
    );
    assert!(key(&w, "op").describe(Domain::One, []).is_err());
    drop(file);
    // A record adds facts only.
    let mut about = Provenance::default();
    about.parameters.insert("damping".into(), "0.5".into());
    assert!(w.begin_result(&plain, &about).is_err());
    // A key without a descriptor is the key of a result with parts.
    assert!(
        w.begin_result(&key(&w, "op"), &Provenance::default())
            .is_err()
    );
}

/// What `verify --deep` finds in a result unlike its descriptor, and what a writer
/// refuses before.
#[test]
fn verify_finds_a_result_unlike_its_descriptor() {
    let problems = |build: &dyn Fn(&mut Writer<Mem>)| {
        let mut w = graph();
        build(&mut w);
        w.commit().unwrap();
        let report = deep(w.sink());
        report
            .problems
            .iter()
            .map(|p| p.what.clone())
            .collect::<Vec<_>>()
    };
    let col = |name, role, data| Col {
        name,
        role,
        nullable: false,
        data,
    };
    let nodes = || Data::U32((0..N).map(Some).collect());
    assert!(
        problems(&|w| {
            let cols = [col("x", Role::Value, nodes())];
            let k = described(w, "ok", Domain::Nodes, &cols);
            write(w, &k, &cols, &[]);
        })
        .is_empty()
    );
    // A column the key names and the file lacks.
    let missing = problems(&|w| {
        let cols = [
            col("x", Role::Value, nodes()),
            col("y", Role::Value, nodes()),
        ];
        let k = described(w, "missing", Domain::Nodes, &cols);
        write(w, &k, &cols[..1], &[]);
    });
    assert!(
        missing.iter().any(|p| p.contains("without its sections")),
        "{missing:?}"
    );
    // A node id past the last node.
    let past = problems(&|w| {
        let cols = [col("node", Role::Node, Data::U32(vec![Some(N)]))];
        let k = described(w, "past", Domain::Rows, &cols);
        write(w, &k, &cols, &[]);
    });
    assert!(
        past.iter()
            .any(|p| p.contains("past the graph's last node")),
        "{past:?}"
    );
    // Rows that are not one per node.
    let short = problems(&|w| {
        let cols = [col("x", Role::Value, Data::U32(vec![Some(1); 2]))];
        let k = described(w, "short", Domain::Nodes, &cols);
        write(w, &k, &cols, &[]);
    });
    assert!(
        short.iter().any(|p| p.contains("not the graph's nodes")),
        "{short:?}"
    );
    // Columns of one result with two row counts; a one-row result of two.
    let uneven = problems(&|w| {
        let cols = [
            col("a", Role::Value, Data::U32(vec![Some(1); 2])),
            col("b", Role::Value, Data::U32(vec![Some(1); 3])),
        ];
        let k = described(w, "uneven", Domain::Pairs, &cols);
        write(w, &k, &cols, &[]);
        let cols = [col("a", Role::Value, Data::U32(vec![Some(1); 2]))];
        let k = described(w, "two", Domain::One, &cols);
        write(w, &k, &cols, &[]);
    });
    assert!(
        uneven.iter().any(|p| p.contains("different row counts")),
        "{uneven:?}"
    );
    assert!(
        uneven.iter().any(|p| p.contains("one-row result")),
        "{uneven:?}"
    );
    // The writer refuses node ids of another type, and nullable keys of a rows result.
    let mut w = graph();
    let k = key(&w, "w")
        .describe(Domain::Rows, [("node", Role::Node), ("g", Role::Group)])
        .unwrap();
    w.begin_result(&k, &Provenance::default()).unwrap();
    assert!(
        w.result_column(&k, &ColumnSpec::new("node", ColumnType::Int64, 1))
            .is_err()
    );
    let nullable = ColumnSpec {
        nullable: true,
        ..ColumnSpec::new("g", ColumnType::UInt32, 1)
    };
    assert!(w.result_column(&k, &nullable).is_err());
    assert!(
        w.result_column(&k, &ColumnSpec::new("other", ColumnType::UInt32, 1))
            .is_err()
    );
}

/// A result of typed values without parts, the form before the stored form, is listed
/// and never served by a key with a descriptor, which names another section.
#[test]
fn a_result_in_the_form_before_is_listed_and_never_served() {
    let mut w = graph();
    let old = key(&w, "pagerank");
    w.add_result(&old, &Provenance::default(), &[0.5_f64; 6])
        .unwrap();
    w.commit().unwrap();
    let listed = Container::open(w.sink()).unwrap().results().unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].form, Form::Values);
    let cols = [Col {
        name: "pagerank",
        role: Role::Value,
        nullable: false,
        data: Data::F64(vec![Some(0.5); 6]),
    }];
    let new = old
        .clone()
        .describe(Domain::Nodes, [("pagerank", Role::Value)])
        .unwrap();
    assert!(
        Container::open(w.sink())
            .unwrap()
            .find_columns(&new)
            .unwrap()
            .is_none()
    );
    write(&mut w, &new, &cols, &[]);
    w.commit().unwrap();
    let file = Container::open(w.sink()).unwrap();
    let forms: Vec<Form> = file.results().unwrap().iter().map(|r| r.form).collect();
    assert_eq!(forms, [Form::Columns, Form::Values]);
    assert!(file.find_columns(&new).unwrap().is_some());
    assert!(deep(w.sink()).is_intact());
}

/// A result of the form before has no column: `verify` finds one under its name, and does
/// not take the column of the result named after it for its own.
#[test]
fn a_column_beside_the_typed_values_of_a_result_is_found() {
    let mut w = graph();
    let key = key(&w, "count");
    let name = key.section_name().unwrap();
    w.add_result(&key, &Provenance::default(), &[3.0_f64])
        .unwrap();
    w.add_section(&format!("{name}.x/arrow/a"), Kind::PRIVATE, b"", None)
        .unwrap();
    w.commit().unwrap();
    let beside = |w: &Writer<Mem>| {
        let found = deep(w.sink()).problems;
        found.iter().any(|p| p.what.contains("typed values beside"))
    };
    assert!(!beside(&w));
    w.add_section(&format!("{name}/arrow/a"), Kind::PRIVATE, b"", None)
        .unwrap();
    w.commit().unwrap();
    assert!(beside(&w));
}

/// A descriptor of a later version (a domain, a role or a parameter under `schema.` this
/// reader does not know) is listed and left unchecked, never reported as damage; a result
/// whose record cannot be read is listed as damaged, and the others are still listed.
#[test]
fn a_descriptor_of_a_later_version_is_listed_not_checked() {
    let mut w = graph();
    let graph_id = w.graph_identity().unwrap().to_string();
    let later: [&[(&str, &str)]; 3] = [
        &[("schema.domain", "edges"), ("schema.column.x", "value")],
        &[("schema.domain", "nodes"), ("schema.column.x", "weight")],
        &[
            ("schema.domain", "nodes"),
            ("schema.column.x", "value"),
            ("schema.order", "x"),
        ],
    ];
    for (i, parameters) in later.iter().enumerate() {
        let mut record = Provenance {
            operation: "later".into(),
            ..Provenance::default()
        };
        record.parameters.insert("graph".into(), graph_id.clone());
        for (k, v) in *parameters {
            record.parameters.insert((*k).into(), (*v).into());
        }
        w.add_provenance(&format!("results/later/{i:032x}.provenance"), &record)
            .unwrap();
    }
    let cols = [Col {
        name: "x",
        role: Role::Value,
        nullable: false,
        data: Data::U32((0..N).map(Some).collect()),
    }];
    let ok = described(&w, "ok", Domain::Nodes, &cols);
    write(&mut w, &ok, &cols, &[]);
    w.add_section("results/lost/0", Kind::RESULT, &[0; 16], None)
        .unwrap();
    w.commit().unwrap();
    let file = file_of(&w);
    let forms: Vec<(String, Form)> = file
        .results()
        .unwrap()
        .into_iter()
        .map(|r| (r.name, r.form))
        .collect();
    assert_eq!(forms.iter().filter(|(_, f)| *f == Form::Unknown).count(), 3);
    assert!(forms.contains(&("results/lost/0".into(), Form::Damaged)));
    assert!(forms.iter().any(|(_, f)| *f == Form::Columns));
    let report = deep(w.sink());
    assert_eq!(
        report
            .unchecked
            .iter()
            .filter(|u| u.contains("later version"))
            .count(),
        3,
        "{:?}",
        report.unchecked
    );
    let problems: Vec<&str> = report
        .problems
        .iter()
        .filter_map(|p| p.section.as_deref())
        .collect();
    assert_eq!(problems, ["results/lost/0"], "{:?}", report.problems);
    assert!(file.find_columns(&ok).unwrap().is_some());
}

/// A result in its stored form is served only under its own key, of this graph, and
/// while the result it was computed from is unchanged (spec § 6, "Lineage"): one stored
/// from another's column is stale once that one is stored again with other values,
/// and listed with what changed; the file still verifies.
#[test]
fn a_stored_result_is_served_only_under_its_key_and_while_its_input_is_unchanged() {
    let mut w = graph();
    let x = |v: u32| {
        [Col {
            name: "x",
            role: Role::Value,
            nullable: false,
            data: Data::U32((0..N).map(|i| Some(i + v)).collect()),
        }]
    };
    let first = described(&w, "first", Domain::Nodes, &x(0));
    let then = described(&w, "then", Domain::Nodes, &x(0));
    write(&mut w, &first, &x(0), &[]);
    let column = format!("{}/arrow/x", first.section_name().unwrap());
    let e = w.get(&column).unwrap();
    let about = Provenance {
        engine: "everygraph test".into(),
        inputs: vec![Input {
            name: e.name.to_string(),
            bytes: e.len,
            modified: None,
            algorithm: SECTION_INPUT.into(),
            digest: e.hash.to_vec(),
        }],
        ..Provenance::default()
    };
    write_about(&mut w, &then, &x(1), &about);
    w.commit().unwrap();
    let served = |w: &Writer<Mem>, key: &ResultKey| file_of(w).find_columns(key).unwrap().is_some();
    assert!(served(&w, &first) && served(&w, &then));
    // Another graph, another version, another parameter: nothing is served.
    let other = ResultKey::new(
        Writer::create(Mem::default())
            .unwrap()
            .graph_identity()
            .unwrap(),
        "first",
        1,
        true,
    )
    .unwrap()
    .describe(Domain::Nodes, [("x", Role::Value)])
    .unwrap();
    let version = ResultKey::new(w.graph_identity().unwrap(), "first", 2, true)
        .unwrap()
        .describe(Domain::Nodes, [("x", Role::Value)])
        .unwrap();
    let parameter = first.clone().with("damping", "0.5").unwrap();
    for key in [&other, &version, &parameter] {
        assert!(!served(&w, key), "{key:?}");
    }
    // The section the key names, of another kind than a record: not served.
    let mut planted = graph();
    let record = format!("{}.provenance", first.section_name().unwrap());
    planted
        .add_section(&record, Kind::PRIVATE, b"x", None)
        .unwrap();
    planted.commit().unwrap();
    assert!(!served(&planted, &first));

    write(&mut w, &first, &x(2), &[]);
    w.commit().unwrap();
    assert!(served(&w, &first));
    assert!(!served(&w, &then));
    let listed = file_of(&w).results().unwrap();
    let stale = listed
        .iter()
        .find(|r| r.name == then.section_name().unwrap())
        .unwrap();
    assert_eq!(stale.changed, [column]);
    assert!(deep(w.sink()).is_intact(), "{:?}", deep(w.sink()).problems);
}

/// Every section under a stored result is one of its columns: another one, whatever its
/// name sorts beside, is found by `verify --deep`.
#[test]
fn a_section_under_a_result_that_is_not_its_column_is_found() {
    let cols = [Col {
        name: "x",
        role: Role::Value,
        nullable: false,
        data: Data::U32((0..N).map(Some).collect()),
    }];
    for rest in ["", "arrow", "arrow/a", "arrow/y", "layout/x/z", "zz"] {
        let mut w = graph();
        let k = described(&w, "op", Domain::Nodes, &cols);
        write(&mut w, &k, &cols, &[]);
        let name = format!("{}/{rest}", k.section_name().unwrap());
        w.add_section(&name, Kind::PRIVATE, b"x", None).unwrap();
        w.commit().unwrap();
        let found: Vec<String> = deep(w.sink())
            .problems
            .into_iter()
            .map(|p| p.what)
            .collect();
        assert!(
            found.iter().any(|p| p.contains("not one of its columns")),
            "{rest:?}: {found:?}"
        );
    }
}

/// A rows result holds no null in a column of node ids or group keys. The writer
/// refuses one; a file whose record calls a nullable column a group key is refused by
/// `verify --deep`, and the same file whose record calls it a value is not.
#[test]
fn a_null_group_key_of_a_rows_result_is_found() {
    let cols = [
        Col {
            name: "node",
            role: Role::Node,
            nullable: false,
            data: Data::U32(vec![Some(0), Some(1), Some(2)]),
        },
        Col {
            name: "g",
            role: Role::Value,
            nullable: true,
            data: Data::U32(vec![Some(4), None, Some(5)]),
        },
    ];
    let mut w = graph();
    let k = described(&w, "groups", Domain::Rows, &cols);
    write(&mut w, &k, &cols, &[]);
    w.commit().unwrap();
    let file = file_of(&w);
    let name = k.section_name().unwrap();
    let record = format!("{name}.provenance");
    let mut parameters = file.read_provenance(&record).unwrap();
    let under: Vec<_> = file
        .entries()
        .iter()
        .filter(|e| e.name.starts_with(&format!("{name}/")))
        .map(|e| {
            let section = file.section(&e.name).unwrap();
            let mut bytes = vec![0; usize::try_from(section.len()).unwrap()];
            section.read_at(0, &mut bytes).unwrap();
            (e.name.to_string(), e.kind, bytes, e.provenance.is_some())
        })
        .collect();
    for (role, refused) in [("value", false), ("group", true)] {
        parameters
            .parameters
            .insert("schema.column.g".into(), role.into());
        let mut w = graph();
        w.add_provenance(&record, &parameters).unwrap();
        for (section, kind, bytes, refers) in &under {
            w.add_section(section, *kind, bytes, refers.then_some(record.as_str()))
                .unwrap();
        }
        w.commit().unwrap();
        let found: Vec<String> = deep(w.sink())
            .problems
            .into_iter()
            .map(|p| p.what)
            .collect();
        let null = found
            .iter()
            .any(|p| p.contains("a null node id or group key"));
        assert_eq!(null, refused, "{role}: {found:?}");
        assert_eq!(found.is_empty(), !refused, "{role}: {found:?}");
    }
}

/// A column of a stored result is read only when both its sections are the result's:
/// a layout of another record is refused, not read; a layout of exactly 64 KiB is read
/// (and refused as no layout), one byte more refused unread. Column errors become the
/// container's errors of the same kind.
#[test]
fn a_column_of_a_result_is_read_only_from_its_own_sections() {
    let cols = [Col {
        name: "x",
        role: Role::Value,
        nullable: false,
        data: Data::U32((0..N).map(Some).collect()),
    }];
    let column_error = |edit: &dyn Fn(&mut Writer<Mem>, &str, &str)| {
        let mut w = graph();
        let k = described(&w, "op", Domain::Nodes, &cols);
        write(&mut w, &k, &cols, &[]);
        let layout = w
            .entries()
            .find(|e| e.kind == Kind::COLUMN_LAYOUT && e.name.starts_with("results/"))
            .unwrap();
        let (name, record) = (layout.name.to_string(), layout.provenance.clone().unwrap());
        edit(&mut w, &name, &record);
        w.commit().unwrap();
        let file = file_of(&w);
        let found = file.find_columns(&k).unwrap().unwrap();
        found
            .column("x")
            .err()
            .map(|e| e.to_string())
            .unwrap_or_default()
    };
    assert_eq!(column_error(&|_, _, _| {}), "");
    let e = column_error(&|w, name, _| {
        w.add_provenance("provenance/other", &Provenance::default())
            .unwrap();
        w.set_provenance(name, Some("provenance/other")).unwrap();
    });
    assert!(e.contains("another record"), "{e}");
    for (len, over) in [(64 << 10, false), ((64 << 10) + 1, true)] {
        let e = column_error(&|w, name, record| {
            w.remove(name).unwrap();
            let garbage = vec![0; len];
            w.add_section(name, Kind::COLUMN_LAYOUT, &garbage, Some(record))
                .unwrap();
        });
        assert_eq!(e.contains("over 64 KiB"), over, "{len}: {e}");
        assert!(!e.is_empty());
    }
    let invalid = ContainerError::from(ColumnError::Invalid("why"));
    assert!(matches!(invalid, ContainerError::InvalidResult("why")));
    let read = ContainerError::from(ColumnError::Read(ReadError::Backend("fault".into())));
    assert!(matches!(read, ContainerError::Read(ReadError::Backend(_))));
    let container = ContainerError::from(ColumnError::Container(ContainerError::InvalidName));
    assert!(matches!(container, ContainerError::InvalidName));
}

/// The statistics of a column of node ids are read when the deep check looks for an id
/// past the last node, and a section of another length than a record's is refused unread.
#[test]
fn the_statistics_of_node_ids_have_the_length_of_a_record() {
    let cols = [Col {
        name: "node",
        role: Role::Node,
        nullable: false,
        data: Data::U32(vec![Some(0)]),
    }];
    for (len, other) in [(112, false), (111, true), (113, true)] {
        let mut w = graph();
        let k = described(&w, "op", Domain::Rows, &cols);
        write(&mut w, &k, &cols, &[]);
        let stats = w
            .entries()
            .find(|e| e.kind == Kind::COLUMN_STATS && e.name.starts_with("results/"))
            .unwrap();
        let (name, record) = (stats.name.to_string(), stats.provenance.clone());
        w.remove(&name).unwrap();
        w.add_section(&name, Kind::COLUMN_STATS, &vec![0; len], record.as_deref())
            .unwrap();
        w.commit().unwrap();
        let problems = deep(w.sink()).problems;
        // The section is a column's too, whose own check names the section.
        let mut of_result = problems.iter().filter(|p| {
            let slashes = |s: &str| s.matches('/').count();
            p.section.as_deref().is_some_and(|s| slashes(s) == 2)
        });
        let found = of_result.next().expect("no statistics");
        assert_eq!(found.what.contains("not 112 bytes"), other, "{problems:?}");
    }
}

/// A column of a result has as many batches as a layout of 64 KiB holds, and no more:
/// the writer refuses what no reader would read.
#[test]
fn a_column_of_a_result_has_the_batches_a_reader_accepts() {
    let cols = [Col {
        name: "x",
        role: Role::Value,
        nullable: false,
        data: Data::U32(Vec::new()),
    }];
    // The header (80 bytes), the name (8) and 40 bytes a batch.
    let most = ((64 << 10) - 88) / 40;
    for (batches, fits) in [(most, true), (most + 1, false)] {
        let mut w = graph();
        let k = described(&w, "op", Domain::Pairs, &cols);
        w.begin_result(&k, &Provenance::default()).unwrap();
        let spec = ColumnSpec {
            batch_rows: 8,
            ..ColumnSpec::new("x", ColumnType::UInt32, 8 * batches)
        };
        match w.result_column(&k, &spec) {
            Ok(mut column) => {
                assert!(fits, "{batches}");
                for _ in 0..batches {
                    column.write_batch(&[Values::U32(&[7; 8])], &[]).unwrap();
                }
                column.finish().unwrap();
            }
            Err(e) => {
                assert!(!fits && matches!(e, ColumnError::TooLarge(_)), "{e}");
                continue;
            }
        }
        w.commit().unwrap();
        let file = file_of(&w);
        let found = file.find_columns(&k).unwrap().unwrap();
        assert_eq!(found.column("x").unwrap().layout().rows(), 8 * batches);
        assert!(deep(w.sink()).is_intact());
    }
}
