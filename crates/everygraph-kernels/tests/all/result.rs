// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The result of an operation (`everygraph_kernels::result`): a kernel's output is
//! checked against its schema, the facts of a run read back as they were written, and
//! ranking is written once, on the type.

#![forbid(unsafe_code)]

use everygraph_core::{Budget, Memory, NodeArray, ReadMode};
use everygraph_kernels::operation::Regime;
use everygraph_kernels::result::{
    Adaptation, Column, ColumnSpec, Domain, Fact, FactSpec, FactType, First, Output,
    ResultColumnType, RunFacts, Schema, Table, Validity,
};

static SCORE: [ColumnSpec; 1] =
    [ColumnSpec::new("score", ResultColumnType::U32, "a score").nullable()];
static FACTS: [FactSpec; 1] = [FactSpec::new("rounds", FactType::Count, "rounds")];

/// A table of the scores `values`, `None` for a null.
fn table(values: &[Option<u32>]) -> Table {
    let memory = Memory::unlimited();
    let v = NodeArray::try_from_fn(&memory, "t", values.len(), |i| values[i].unwrap_or(0)).unwrap();
    let valid = Validity::from_fn(&memory, values.len(), |i| values[i].is_some()).unwrap();
    let n = u32::try_from(values.len()).unwrap();
    let output = Output::column("score", Column::U32(v)).with_valid(vec![("score", valid)]);
    Table::new(
        Schema::nodes(&SCORE, First::Highest("score")).facts(&FACTS),
        output,
        n,
    )
    .unwrap()
}

fn top(t: &Table, n: usize, memory: &Memory) -> Vec<u64> {
    t.top(First::Highest("score"), &(0..t.rows()), n, memory)
        .unwrap()
        .rows
}

#[test]
fn the_top_is_largest_first_ties_in_row_order_nulls_out() {
    let memory = Memory::unlimited();
    // A null is never a value: the largest `u32` is one.
    let t = table(&[
        Some(3),
        Some(9),
        None,
        Some(9),
        Some(1),
        Some(u32::MAX),
        Some(0),
    ]);
    assert_eq!(top(&t, 4, &memory), [5, 1, 3, 0]);
    assert_eq!(top(&t, 100, &memory), [5, 1, 3, 0, 4, 6]);
    assert!(top(&t, 0, &memory).is_empty());
    let small = Memory::from(std::sync::Arc::new(Budget::new(8)));
    assert!(
        t.top(First::Highest("score"), &(0..t.rows()), 1, &small)
            .is_err(),
        "the array of every row is budgeted"
    );
}

/// The order is `f64::total_cmp`: a NaN is above +inf, one with the sign bit below -inf, and
/// a column of no row gives none.
#[test]
fn the_top_ranks_a_nan_above_infinity() {
    let memory = Memory::unlimited();
    let values = [1.0, f64::INFINITY, -f64::NAN, f64::NAN, f64::NEG_INFINITY];
    let value = |i: usize| Some(values[i]);
    let of = |n: usize| {
        everygraph_kernels::result::top(5, n, value, &memory)
            .unwrap()
            .rows
    };
    assert_eq!(of(5), [3, 1, 0, 4, 2]);
    assert!(of(0).is_empty());
}

#[test]
fn the_top_agrees_with_a_full_sort() {
    let memory = Memory::unlimited();
    let mut x = 0x9E37_79B9_u32;
    let values: Vec<u32> = (0..5000)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x % 50
        })
        .collect();
    let t = table(&values.iter().copied().map(Some).collect::<Vec<_>>());
    let mut all: Vec<u64> = (0..5000).collect();
    let at = |i: u64| values[usize::try_from(i).unwrap()];
    all.sort_by(|a, b| at(*b).cmp(&at(*a)).then(a.cmp(b)));
    for n in [0, 1, 7, 49, 50, 51, 4999, 5000, 6000] {
        assert_eq!(top(&t, n, &memory), all[..n.min(5000)], "{n}");
    }
}

/// What a person sees first follows the schema: the lowest values first where it says so,
/// a null in none of them, ties in row order.
#[test]
fn the_first_rows_are_those_the_schema_declares() {
    let memory = Memory::unlimited();
    let values = [Some(2), None, Some(0), Some(1), Some(0)];
    let first = |first| {
        let column = NodeArray::try_from_fn(&memory, "t", 5, |i| values[i].unwrap_or(0)).unwrap();
        let valid = Validity::from_fn(&memory, 5, |i| values[i].is_some()).unwrap();
        let output =
            Output::column("score", Column::U32(column)).with_valid(vec![("score", valid)]);
        let table = Table::new(Schema::nodes(&SCORE, first), output, 5).unwrap();
        assert!(table.groups(&memory).unwrap().is_none());
        table
            .top(first, &(0..table.rows()), 3, &memory)
            .unwrap()
            .rows
    };
    assert_eq!(first(First::Highest("score")), [0, 3, 2]);
    assert_eq!(first(First::Lowest("score")), [2, 4, 3]);
}

/// The groups of a result are a row each, the most nodes first and a tie by number, whatever
/// the order of the numbers; a number of no node has no row, and no node gives no row.
#[test]
fn the_groups_of_a_result_are_the_largest_first() {
    static GROUPS: [ColumnSpec; 2] =
        ColumnSpec::new("group", ResultColumnType::U32, "a group").groups();
    static COLUMNS: [ColumnSpec; 1] = [ColumnSpec::new("group", ResultColumnType::U32, "a group")];
    let memory = Memory::unlimited();
    let groups = |of: &[u32]| {
        let column = NodeArray::try_from_fn(&memory, "t", of.len(), |i| of[i]).unwrap();
        let schema = Schema::nodes(&COLUMNS, First::Groups(&GROUPS));
        let output = Output::column("group", Column::U32(column));
        let nodes = u32::try_from(of.len()).unwrap();
        let table = Table::new(schema, output, nodes).unwrap();
        let groups = table.groups(&memory).unwrap().unwrap();
        assert_eq!(groups.schema().domain, Domain::Rows);
        let columns: Vec<_> = groups.columns().collect();
        assert_eq!([columns[0].0.name, columns[1].0.name], ["group", "nodes"]);
        (0..groups.rows())
            .map(|i| [0, 1].map(|c: usize| columns[c].1.integer(i, None).unwrap()))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        groups(&[0, 1, 2, 2, 1, 2, 3]),
        [[2, 3], [1, 2], [0, 1], [3, 1]]
    );
    assert_eq!(groups(&[4, 1, 4]), [[4, 2], [1, 1]]);
    assert!(groups(&[]).is_empty());
}

/// An output unlike its schema is refused: another name, type or order of columns,
/// rows that are not one per node, a fact it does not declare or of another type.
#[test]
fn an_output_unlike_its_schema_is_refused() {
    let memory = Memory::unlimited();
    let col = |n: usize| NodeArray::try_from_fn(&memory, "t", n, |_| 1_u32).unwrap();
    let schema = Schema::nodes(&SCORE, First::Highest("score")).facts(&FACTS);
    let ok = Table::new(schema, Output::column("score", Column::U32(col(3))), 3);
    assert!(ok.is_ok());
    for (output, nodes) in [
        (Output::column("other", Column::U32(col(3))), 3),
        (Output::column("score", Column::Node(col(3))), 3),
        (Output::column("score", Column::U32(col(2))), 3),
        (Output::default(), 3),
        (
            Output::column("score", Column::U32(col(3)))
                .with_facts(vec![("rounds", Fact::Bool(true))]),
            3,
        ),
        (
            Output::column("score", Column::U32(col(3)))
                .with_facts(vec![("other", Fact::Count(1))]),
            3,
        ),
    ] {
        assert!(Table::new(schema, output, nodes).is_err());
    }
    let one = Schema {
        domain: Domain::One,
        ..schema
    };
    assert!(Table::new(one, Output::column("score", Column::U32(col(2))), 3).is_err());
    assert!(Table::new(one, Output::column("score", Column::U32(col(1))), 3).is_ok());
}

/// The facts of a run read back from their record as they were written; a fact that
/// does not read back as its type is absent, never 0.
#[test]
fn the_facts_of_a_run_read_back_from_their_record() {
    let mut t = table(&[Some(1), Some(2), Some(3)]);
    let mut facts = Output::default().with_facts(vec![("rounds", Fact::Count(7))]);
    let memory = Memory::unlimited();
    facts.columns.push((
        "score",
        Column::U32(
            NodeArray::try_from_fn(&memory, "t", 3, |i| u32::try_from(i).unwrap()).unwrap(),
        ),
    ));
    t = Table::new(*t.schema(), facts, 3).unwrap();
    // Every field set, so that each reads back by its own name.
    t.run = RunFacts {
        regime: Some(Regime::Streamed),
        read_mode: Some(ReadMode::Mapped),
        resident_share: Some(0.25),
        threads: Some(4),
        reserved: vec![("frontier".into(), 12)],
        estimate: Some(0),
        peak: Some(0),
        untracked: Some(6),
        passes_counted: Some(2),
        passes: Some(3),
        bytes_read: Some(1 << 40),
        read_ns: Some(8),
        fixed_ns: Some(9),
        adaptations: vec![Adaptation {
            pass: 1,
            what: "batch".into(),
            why: "slow reads".into(),
        }],
        wall_ns: Some(10),
        cpu_ns: Some(5),
    };
    let record = t.record();
    let back = table(&[Some(1), Some(2), Some(3)])
        .recorded(record.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    assert_eq!(back.run, t.run);
    assert_eq!(back.fact("rounds"), Some(Fact::Count(7)));
    assert_eq!(back.run.estimate_error(), Some(0.0));
    let broken = table(&[Some(1)]).recorded([("rounds", "seven"), ("threads", "x")]);
    assert_eq!(broken.fact("rounds"), None);
    assert_eq!(broken.run.threads, None);
    let over = RunFacts {
        estimate: Some(10),
        peak: Some(0),
        ..RunFacts::default()
    };
    assert_eq!(
        over.estimate_error(),
        None,
        "undefined where the actual is 0 (P-9)"
    );
    let under = RunFacts {
        estimate: Some(6),
        peak: Some(8),
        ..RunFacts::default()
    };
    assert_eq!(
        under.estimate_error(),
        Some(0.25),
        "(actual − estimate) / actual"
    );
}

/// The read rate is bytes over read time, and the compute per GB processor time over
/// bytes; each is absent, never 0 or infinite, where a count it divides by is 0 or
/// either count was not measured.
#[test]
fn the_rates_of_a_run_are_absent_where_they_would_divide_by_zero() {
    let facts = |bytes_read, read_ns, cpu_ns| RunFacts {
        bytes_read,
        read_ns,
        cpu_ns,
        ..RunFacts::default()
    };
    for (bytes, ns, cpu, rate, per_gb) in [
        (Some(6_000), Some(3_000), Some(15_000), Some(2e9), Some(2.5)),
        (Some(6_000), Some(0), Some(0), None, None),
        (Some(0), Some(3_000), Some(15_000), Some(0.0), None),
        (None, Some(3_000), Some(15_000), None, None),
        (Some(6_000), None, None, None, None),
    ] {
        let run = facts(bytes, ns, cpu);
        assert_eq!(run.read_rate(), rate, "{run:?}");
        assert_eq!(run.compute_per_gb(), per_gb, "{run:?}");
    }
}
