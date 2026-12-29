// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What the engine plans a call with, from its entry (`everygraph_kernels::operation`):
//! the values a call takes, a byte formula as one count times a size, the counted work
//! of every entry on any counts, and the checkpoint that an entry declares and that its
//! run's lanes carry to the kernel. The engine's planning at the checkpoint is tested in
//! `everygraph-engine` (`tests/declared`).

#![forbid(unsafe_code)]

use everygraph_core::{InsufficientBudget, Memory};
use everygraph_kernels::edge_map::{EdgeMap, Error, Raw, Settings, Source};
use everygraph_kernels::operation::{
    Access, ArgError, Args, Building, BuiltValue, Bytes, Checkpoint, Counting, Counts, Derived,
    Entry, Holder, Holds, Kernel, KernelInput, Needs, NodeList, Param, Range, Representation, SUM,
    Times, Type, Usage, Value,
};
use proptest::prelude::*;

/// A formula's value is each of its sizes times its count, plus its fixed part, however
/// it is built. It has one term when exactly one of its sizes per node, per entry and
/// per worker is not 0 and it has no fixed part: that size and its own count.
#[test]
fn a_formula_is_its_sizes_times_their_counts() {
    let counts = Counts {
        nodes: 7,
        entries: 11,
        max_degree: 3,
        directed: false,
        in_lists: false,
        weighted: false,
        repeats: false,
        workers: 13,
    };
    let sizes = [0, 1, 5];
    let formulas = sizes.iter().flat_map(|&n| sizes.map(|e| (n, e)));
    let formulas = formulas.flat_map(|(n, e)| sizes.map(|w| (n, e, w)));
    for (per_node, per_entry, per_worker, fixed) in
        formulas.flat_map(|(n, e, w)| [0, 1].map(|f| (n, e, w, f)))
    {
        let bytes = Bytes::nodes(per_node)
            .and_entries(per_entry)
            .and_workers(per_worker)
            .and(fixed);
        let fixed_first = Bytes::fixed(fixed)
            .and_entries(per_entry)
            .and_workers(per_worker);
        assert_eq!(
            fixed_first,
            Bytes {
                per_node: 0,
                ..bytes
            }
        );
        let terms = [
            (u64::from(counts.nodes), per_node),
            (counts.entries, per_entry),
            (counts.workers, per_worker),
        ];
        let mut set = terms.iter().filter(|(_, size)| *size > 0);
        let one = match (set.next(), set.next(), fixed) {
            (Some(&term), None, 0) => Some(term),
            _ => None,
        };
        let value = terms.iter().map(|(count, size)| count * size).sum::<u64>() + fixed;
        assert_eq!(bytes.of(&counts), value, "{bytes:?}");
        assert_eq!(bytes.term(&counts), one, "{bytes:?}");
    }
}

/// A checkpoint that refuses every count.
#[derive(Debug)]
struct Refusing;

impl Checkpoint for Refusing {
    fn reached(&self, counted: &[(&'static str, Holds)]) -> Result<bool, InsufficientBudget> {
        let (holder, holds) = counted[0];
        Err(InsufficientBudget::new(holder, holds.least, 0))
    }
}

/// An entry says what its kernel counts before its checkpoint, and the kernel reaches
/// the checkpoint its run gives the lanes; a run that nothing plans passes every count.
#[test]
fn the_kernel_reaches_the_checkpoint_of_its_run() {
    const KEPT: &str = "the lists it keeps";
    const COUNTING: Counting = Counting {
        first: KEPT,
        then: Some("the others"),
    };
    let entry = everygraph_kernels::operations()[0];
    let says = |entry: Entry| {
        let entry: &'static Entry = Box::leak(Box::new(entry));
        entry.variants(1).remove(0).counting()
    };
    assert_eq!(says(*entry), None);
    assert_eq!(says(entry.checkpoint(|_| COUNTING)), Some(COUNTING));
    let (offsets, targets) = (vec![0_u64, 1, 1], vec![1_u32]);
    let csr = Raw::new(&offsets, &targets).unwrap();
    let memory = Memory::unlimited();
    EdgeMap::with(&csr, &memory, Settings::default(), |plan| {
        let counted: &[_] = &[(KEPT, Holds::exactly(64))];
        let lanes = KernelInput::out(&plan, false);
        assert_eq!(lanes.checkpoint.reached(counted), Ok(false));
        let lanes = lanes.with_checkpoint(&Refusing);
        assert_eq!(
            lanes.checkpoint.reached(counted),
            Err(InsufficientBudget::new(KEPT, 64, 0))
        );
    });
}

/// A value of another type than `ty`.
fn other_than(ty: Type) -> Value {
    match ty {
        Type::Bool => Value::Count(1),
        _ => Value::Bool(true),
    }
}

/// Values of type `ty` just outside `range`, when it has an outside.
fn outside(ty: Type, range: Range) -> Vec<Value> {
    match range {
        Range::Whole(a, b) => [a.checked_sub(1), b.checked_add(1)]
            .into_iter()
            .flatten()
            .filter_map(|x| match ty {
                Type::Count => u32::try_from(x).ok().map(Value::Count),
                _ => Some(Value::Int(x)),
            })
            .collect(),
        Range::Real(a, b) => [a - 1.0, b + 1.0, f64::NAN]
            .into_iter()
            .filter(|x| !(a..=b).contains(x))
            .map(Value::Real)
            .collect(),
    }
}

/// Parameters with a range of each type, besides the registry's.
static RANGED: [Param; 3] = [
    Param::count("count", 1, "").range(Range::at_least(1)),
    Param::int("int", 0, "").range(Range::Whole(-2, 2)),
    Param::real("real", 0.5, "").range(Range::Real(0.0, 1.0)),
];

/// Every entry takes only values of its parameters' types, choices and ranges, and every
/// parameter without a default; each refusal names the parameter. A call's key holds
/// its flag first, then each parameter but those left out at their value, the unset ones
/// and the one that selects the rows, also when a call sets it.
#[test]
fn a_call_takes_only_the_values_of_its_parameters() {
    let ranged: &'static Entry = Box::leak(Box::new(
        everygraph_kernels::operations()[0].params(&RANGED),
    ));
    for &entry in everygraph_kernels::operations().iter().chain([&ranged]) {
        let given = |name, value| entry.call([(name, value)]).map(drop).unwrap_err();
        assert_eq!(
            given("no such parameter", Value::Unset),
            ArgError::Unknown("no such parameter".into())
        );
        for p in entry.params {
            let what = format!("{} {}", entry.name, p.name);
            match p.default {
                None => {
                    let e = entry.call([]).map(drop).unwrap_err();
                    assert_eq!(e, ArgError::Missing(p.name), "{what}");
                    assert_eq!(e.to_string(), format!("{} is required", p.name));
                }
                Some(d) => {
                    let call = entry.call([(p.name, Value::from(d))]);
                    assert!(call.is_ok() || entry.params.iter().any(|q| q.default.is_none()));
                }
            }
            assert_eq!(
                given(p.name, other_than(p.ty)),
                ArgError::Type(p.name),
                "{what}"
            );
            if let Type::Choice(_) = p.ty {
                assert_eq!(
                    given(p.name, Value::Choice("no such choice")),
                    ArgError::Type(p.name),
                    "{what}"
                );
            }
            for value in p.range.map(|r| outside(p.ty, r)).unwrap_or_default() {
                let e = given(p.name, value.clone());
                let ArgError::Range { name, range, .. } = &e else {
                    panic!("{what}: {value:?} gave {e:?}");
                };
                assert_eq!((*name, Some(*range)), (p.name, p.range), "{what}");
                let text = e.to_string();
                assert!(text.starts_with(&format!("{} must be ", p.name)), "{text}");
            }
        }
        let with_rows = |call: everygraph_kernels::operation::Call| {
            let rows = entry.rows.map(|r| {
                call.with(
                    r,
                    Value::Nodes(NodeList::new([0, 1], &Memory::unlimited()).unwrap()),
                )
                .unwrap()
            });
            [Some(call), rows].into_iter().flatten()
        };
        for call in entry.variants(0).into_iter().flat_map(with_rows) {
            let keys = call.parameters();
            let mut names = keys.iter().map(|k| k.0);
            if let Some(flag) = entry.flag {
                assert_eq!(names.next(), Some(flag), "{}", entry.name);
            }
            for (p, v) in call.args().iter() {
                let left_out = *v == Value::Unset || entry.rows == Some(p.name);
                assert_eq!(
                    keys.iter().any(|k| k.0 == p.name),
                    !left_out,
                    "{} {}",
                    entry.name,
                    p.name
                );
            }
        }
    }
}

/// A range says which values it holds, in words.
#[test]
fn a_range_reads_as_its_bounds() {
    for (range, text) in [
        (Range::at_least(2), "at least 2"),
        (Range::Whole(i64::MIN, 4), "at most 4"),
        (Range::Whole(1, 4), "between 1 and 4"),
        (Range::Real(0.5, f64::INFINITY), "at least 0.5"),
        (Range::Real(f64::NEG_INFINITY, 0.5), "at most 0.5"),
        (Range::Real(0.0, 1.0), "between 0 and 1"),
    ] {
        assert_eq!(range.to_string(), text);
    }
}

fn counts() -> impl Strategy<Value = Counts> {
    (
        prop_oneof![0..64_u32, 0..=u32::MAX],
        prop_oneof![0..64_u64, 0..=u64::MAX >> 16],
        prop_oneof![0..64_u32, any::<u32>()],
        any::<[bool; 4]>(),
        1..=256_u64,
    )
        .prop_map(
            |(nodes, entries, max_degree, [directed, in_lists, weighted, repeats], workers)| {
                Counts {
                    nodes,
                    entries,
                    max_degree,
                    directed,
                    in_lists,
                    weighted,
                    repeats,
                    workers,
                }
            },
        )
}

/// The number of nodes, as a representation an entry declares.
struct Nodes;

impl Kernel<BuiltValue> for Nodes {
    fn run<S: Source>(
        &self,
        _: &Args,
        lanes: &KernelInput<'_, '_, '_, S>,
        _: &Memory,
    ) -> Result<BuiltValue, Error> {
        Ok((Box::new(lanes.out.nodes()), 0))
    }
}

const NODES: Derived = Derived {
    name: "nodes",
    phase: "counting",
    step: "count the nodes",
    holds: "count of the nodes",
    reused_by: "calls",
    needs: Needs::OUT,
    work: |_| Building {
        holders: Vec::new(),
        readers: 0,
        passes: Vec::new(),
        adds: SUM,
        held: Holder::exact("count of the nodes", Bytes::ZERO, &[]),
    },
    build: &Nodes,
};

/// The same representation, from the in-lists.
const TURNED: Derived = Derived {
    needs: Needs::OUT.with(Representation::InLists, Usage::Needs),
    ..NODES
};

/// Another, from the projection.
const MERGED: Derived = Derived {
    name: "merged",
    needs: Needs::OUT.with(Representation::Projection, Usage::Needs),
    ..NODES
};

/// A representation that an entry declares is keyed by its name. A call that names one
/// needs it, and reads what its build reads, while its kernel uses only what the entry
/// says besides.
#[test]
fn a_declared_representation_is_a_need_of_its_call() {
    let (nodes, turned) = (Representation::Own(&NODES), Representation::Own(&TURNED));
    let merged = Representation::Own(&MERGED);
    assert_eq!(nodes, turned);
    assert_ne!(nodes, merged);
    assert!(Representation::ALL.iter().all(|&rep| rep != nodes));
    let of = |own| Needs::OUT.with(Representation::Raw, Usage::Helps).own(own);
    let (plain, both) = (of(&[&NODES]), of(&[&NODES, &MERGED]));
    for (needs, rep, usage) in [
        (plain, nodes, Usage::Needs),
        (plain, merged, Usage::Never),
        (plain, Representation::Raw, Usage::Helps),
        (both, nodes, Usage::Needs),
        (both, merged, Usage::Needs),
        (both, Representation::Projection, Usage::Never),
    ] {
        assert_eq!(needs.get(rep), usage, "{rep:?} of {needs:?}");
    }
    assert!(both.reads(Representation::Projection) && !plain.reads(Representation::Projection));
    // The lists of a directed graph that each needs to have: none, those both ways, and
    // the in-lists.
    let lists = |needs: Needs| (needs.reads_in(), needs.requires_in());
    assert_eq!(lists(plain), (false, false));
    assert_eq!(lists(both), (true, true));
    assert_eq!(lists(of(&[&TURNED])), (true, true));
    let with = || Needs::OUT.with(Representation::Own(&NODES), Usage::Needs);
    assert!(std::panic::catch_unwind(with).is_err());
}

proptest! {
    #![proptest_config(everygraph_oracle::strategies::config(64))]

    /// The counted work of every call of every entry, on any counts: a holder never
    /// reaches less than it needs, its blocks of `from` bytes are at most its bytes over
    /// `from`, it writes scratch only when it works in less; the passes of the work's
    /// stages add up, and it reads by frontiers when one pass does. A node set holds a word
    /// per 64 nodes and less than as many again for its marks.
    #[test]
    fn every_entry_counts_its_work_consistently(c in counts(), from in 1..=1_u64 << 22) {
        for entry in everygraph_kernels::operations() {
            for call in entry.variants(0) {
                let work = call.work(&c);
                for h in work.holders() {
                    let (least, most) = (h.least(&c), h.most(&c));
                    prop_assert!(most.is_none_or(|m| m >= least), "{}: {}", entry.name, h.name);
                    let bytes = most.unwrap_or(least).max(least);
                    let blocks = h.blocks(&c, from);
                    prop_assert!(blocks <= bytes / from, "{}: {}", entry.name, h.name);
                    if h.elastic.is_none() {
                        prop_assert_eq!(h.scratch(&c), 0);
                    }
                }
                let mixed = work.passes().any(|p| p.access == Access::Mixed);
                prop_assert_eq!(work.access() == Access::Mixed, mixed);
                let open = work.passes().find_map(|p| match p.times {
                    Times::Open(why) => Some(why),
                    Times::Between(..) => None,
                });
                match (work.times(), open) {
                    (Times::Open(why), Some(first)) => prop_assert_eq!(why, first),
                    (Times::Between(low, high), None) => {
                        let sum = |f: fn(u64, u64) -> u64| {
                            work.passes().map(|p| match p.times {
                                Times::Between(a, b) => f(a, b),
                                Times::Open(_) => 0,
                            }).fold(0_u64, u64::saturating_add)
                        };
                        prop_assert_eq!((low, high), (sum(|a, _| a), sum(|_, b| b)));
                        prop_assert!(low <= high);
                    }
                    (times, open) => prop_assert!(false, "{times:?} with {open:?}"),
                }
            }
        }
        let words = u64::from(c.nodes).div_ceil(64);
        prop_assert!(c.node_set() >= 8 * words && c.node_set() <= 8 * (2 * words + 1));
    }
}
