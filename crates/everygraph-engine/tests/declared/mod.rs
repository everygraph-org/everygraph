// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Entries declared in the tests, for the goldens of the text and the document of a plan:
//! their holders are fixed here, so a golden changes only when the planner or its text
//! changes, never when a kernel's entry or the ingest's plan does. They are planned,
//! never run.

#![allow(dead_code, reason = "each test binary plans some of the entries")]

use everygraph_core::Memory;
use everygraph_kernels::edge_map::{Error, Source};
use everygraph_kernels::operation::{
    Arg, Args, Bytes, Capabilities, Category, ColumnSpec, Entry, First, Holder, Kernel,
    KernelInput, Needs, Output, Param, Pass, Representation, ResultColumnType, Returns, Schema,
    Times, Usage, Work, kind,
};

static RANKS: [ColumnSpec; 1] = [ColumnSpec::new("rank", ResultColumnType::F64, "a rank")];

static RANKING_PARAMS: [Param; 2] = [
    Param::real(
        "damping",
        0.85,
        "the share of a rank that follows the edges",
    ),
    Param::count("max_iter", 100, "the most passes"),
];

const MAX_ITER: Arg<kind::Count> = Arg::new(&RANKING_PARAMS, "max_iter");

/// A stable entry of exact holders, 32 bytes a node, that reads the lists in up to
/// `max_iter` + 1 scans with one reader a thread, and the in-lists of a directed graph.
pub static RANKING: Entry = Entry::new(
    "ranking",
    Category::Centrality,
    "a rank for each node",
    Returns::Fixed(Schema::nodes(&RANKS, First::Highest("rank"))),
    |args, _| {
        Work::one(
            "compute ranks",
            vec![
                Holder::exact("strengths", Bytes::nodes(8), &["strengths"]),
                Holder::exact("ranks", Bytes::nodes(24), &["ranks"]),
            ],
            1,
            vec![Pass::scan(
                "ranks",
                Times::Between(1, 1 + u64::from(args.get(MAX_ITER))),
            )],
        )
    },
    &Planned,
)
.params(&RANKING_PARAMS)
.sheet(Capabilities::STABLE)
.needs(|_, directed| {
    Ok(if directed {
        Needs::OUT.with(Representation::InLists, Usage::Needs)
    } else {
        Needs::OUT
    })
});

static LABELS: [ColumnSpec; 1] = [ColumnSpec::new("label", ResultColumnType::U32, "a label")];

/// A stable entry of one exact holder, 12 bytes a node and 24 besides, that reads the
/// lists once.
pub static JOINING: Entry = Entry::new(
    "joining",
    Category::Community,
    "a label for each node",
    Returns::Fixed(Schema::nodes(&LABELS, First::Highest("label"))),
    |_, _| {
        Work::one(
            "join labels",
            vec![Holder::exact(
                "labels and roots",
                Bytes::nodes(12).and(24),
                &["labels"],
            )],
            1,
            vec![Pass::scan("labels", Times::exactly(1))],
        )
    },
    &Planned,
)
.sheet(Capabilities::STABLE);

static GROUPS: [ColumnSpec; 1] = [ColumnSpec::new("group", ResultColumnType::U32, "a group")];

/// An entry whose state grows with the entries and the threads more than with the nodes: at
/// most 36 bytes a node, 24 an entry, and a table of 200 MB for each thread, with two
/// readers a thread.
pub static GROUPING: Entry = Entry::new(
    "grouping",
    Category::Community,
    "a group for each node",
    Returns::Fixed(Schema::nodes(&GROUPS, First::Highest("group"))),
    |_, _| {
        Work::one(
            "find groups",
            vec![
                Holder::upper("levels", Bytes::nodes(36)),
                Holder::upper("quotient graphs", Bytes::ZERO.and_entries(24)),
                Holder::upper("group tables", Bytes::ZERO.and_workers(200_000_000)),
            ],
            2,
            vec![Pass::scan("groups", Times::Between(1, 24))],
        )
    },
    &Planned,
);

/// An entry as its author declares it who cannot say how much its frontier can take (ADR 0032,
/// "A holder without a bound"): 24 bytes a node, and the frontier.
const SEARCH: Entry = Entry::new(
    "searching",
    Category::Structure,
    "a group for each node",
    Returns::Fixed(Schema::nodes(&GROUPS, First::Highest("group"))),
    |_, _| {
        Work::one(
            "search",
            vec![
                Holder::exact("per-node state", Bytes::nodes(24), &["groups"]),
                Holder::unknown("frontier", &["frontier"]),
            ],
            1,
            vec![Pass::mixed("rounds", Times::Open("rounds that double"))],
        )
    },
    &Planned,
);

pub static SEARCHING: Entry = SEARCH;

/// The same, declared stable: refused.
pub static SEARCHING_STABLE: Entry = SEARCH.sheet(Capabilities::STABLE);

/// The kernel of the declared entries, which the tests only plan.
struct Planned;

impl Kernel for Planned {
    fn run<S: Source>(
        &self,
        _: &Args,
        _: &KernelInput<'_, '_, '_, S>,
        _: &Memory,
    ) -> Result<Output, Error> {
        unreachable!("a declared entry is planned, never run")
    }
}

/// Operations whose kernel counts first, declared as a crate of algorithms declares one: it
/// counts the entries it keeps (all, those of an even target, or those of target 0), says so
/// at its checkpoint (or, `unsaid`, keeps all and says nothing of them), and only then holds
/// 8 bytes for each and for each node.
/// `counting` bounds them by 8 bytes an entry and a node, which keeping all reaches, and
/// from below by 8 bytes a node; `gathering` declares no bound for them. `splitting` has the
/// bounds of `counting`, and counts in two steps: the lists of the first half of the nodes,
/// which bound those of the second half by their entries, then these. After the
/// checkpoint the kernel also holds 64 bytes a node that it does not count there: an
/// upper bound to the end. On a directed graph they need the in-lists, and read the
/// out-lists.
#[allow(
    clippy::cast_possible_truncation,
    reason = "counts of a test graph far below 2^32"
)]
pub mod counting {
    use everygraph_core::{Memory, NodeArray, par};
    use everygraph_kernels::edge_map::{Error, Source, all, one_segment_mut};
    use everygraph_kernels::operation::{
        Arg, Args, Bytes, Capabilities, Category, Column, ColumnSpec, Counting, Counts, Entry,
        First, Holder, Holds, Kernel, KernelInput, Needs, Output, Param, Pass, Representation,
        ResultColumnType, Returns, Schema, Times, Usage, Work, kind,
    };

    static PARAMS: [Param; 1] = [Param::choice(
        "keep",
        &["all", "even", "first", "unsaid"],
        "all",
        "the entries it keeps, by their target",
    )];

    const KEEP: Arg<kind::Choice> = Arg::new(&PARAMS, "keep");

    /// The kept entries, 8 bytes each and 8 bytes a node: a name too long for its column.
    pub const KEPT: &str = "kept entries, 8 bytes each and a node";

    static COLUMNS: [ColumnSpec; 1] = [ColumnSpec::new(
        "kept",
        ResultColumnType::U64,
        "the entries kept",
    )];

    /// The entry `name` whose work is `work`, run by `kernel`.
    const fn entry(
        name: &'static str,
        work: fn(&Args, &Counts) -> Work,
        kernel: &'static Keeping,
    ) -> Entry {
        Entry::new(
            name,
            Category::Structure,
            "the entries of each node that it keeps",
            Returns::Fixed(Schema::nodes(&COLUMNS, First::Highest("kept"))),
            work,
            kernel,
        )
        .params(&PARAMS)
        .needs(|_, directed| {
            Ok(if directed {
                Needs::OUT.with(Representation::InLists, Usage::Needs)
            } else {
                Needs::OUT
            })
        })
        .checkpoint(|_| Counting {
            first: "the kept lists",
            then: None,
        })
    }

    /// The work of a run that holds `kept` for the entries it keeps.
    fn work(kept: Holder) -> Work {
        Work::one(
            "count and keep",
            vec![
                Holder::exact("counts", Bytes::nodes(8), &["counts"]),
                kept,
                Holder::upper("spare", Bytes::nodes(64)),
            ],
            1,
            vec![Pass::scan("entries", Times::exactly(1))],
        )
    }

    /// The kept entries, within their bounds.
    fn bounded() -> Holder {
        Holder::upper(KEPT, Bytes::nodes(8).and_entries(8)).at_least(Bytes::nodes(8))
    }

    pub static COUNTING: Entry = entry("counting", |_, _| work(bounded()), &AT_ONCE);

    /// The work of [`COUNTING`], with a table of `bytes` for each thread.
    fn with_tables(bytes: u64) -> Work {
        let mut work = work(bounded());
        let tables = Holder::upper("tables", Bytes::ZERO.and_workers(bytes));
        work.stages[0].holders.push(tables);
        work
    }

    /// As [`COUNTING`], with a table of 16 MiB for each thread: its budget for all the
    /// threads is well above the one for one thread.
    pub static TALLYING: Entry = entry("tallying", |_, _| with_tables(1 << 24), &AT_ONCE);

    /// What a kernel that counts in two steps counts.
    const HALVES: Counting = Counting {
        first: "the first half of the kept lists",
        then: Some("the other half"),
    };

    /// As [`COUNTING`], in two steps.
    pub static SPLITTING: Entry =
        entry("splitting", |_, _| work(bounded()), &IN_TWO).checkpoint(|_| HALVES);

    /// As [`SPLITTING`], with a table of 1 MiB for each thread, in at most a pass for each step.
    pub static DEALING: Entry = entry(
        "dealing",
        |_, _| {
            let mut work = with_tables(1 << 20);
            work.stages[0].passes = vec![Pass::scan("entries", Times::Between(1, 2))];
            work
        },
        &IN_TWO,
    )
    .checkpoint(|_| HALVES);

    /// As [`TALLYING`], of calls that are not deterministic: what a run keeps changes with its
    /// threads, one entry in as many as they are.
    pub static DRIFTING: Entry =
        entry("drifting", |_, _| with_tables(1 << 24), &DRIFTS).sheet(Capabilities {
            deterministic: false,
            ..Capabilities::STABLE
        });

    pub static GATHERING: Entry = entry(
        "gathering",
        |_, _| work(Holder::unknown(KEPT, &[KEPT])),
        &AT_ONCE,
    );

    const AT_ONCE: Keeping = Keeping {
        in_two: false,
        drifts: false,
    };
    const IN_TWO: Keeping = Keeping {
        in_two: true,
        ..AT_ONCE
    };
    const DRIFTS: Keeping = Keeping {
        drifts: true,
        ..AT_ONCE
    };

    struct Keeping {
        /// Whether it counts in two steps.
        in_two: bool,
        /// Whether what it keeps changes with its threads.
        drifts: bool,
    }

    impl Kernel for Keeping {
        fn run<S: Source>(
            &self,
            args: &Args,
            lanes: &KernelInput<'_, '_, '_, S>,
            memory: &Memory,
        ) -> Result<Output, Error> {
            let n = lanes.out.nodes() as usize;
            let keep = args.get(KEEP);
            let threads = par::sum_over_threads(|| Some(1)).filter(|_| self.drifts);
            let nth = threads.unwrap_or(1) as usize;
            // The kept entries of each list, and in the upper half its length.
            let mut counts = NodeArray::try_from_fn(memory, "counts", n, |_| 0_u64)?;
            lanes.out.scan(
                one_segment_mut(&mut counts)?,
                all,
                |(): &mut (), o, i, row, _| {
                    let kept = row.list.iter().filter(|v| {
                        v.index() % nth == 0
                            && match keep {
                                "all" | "unsaid" => true,
                                "even" => v.index() % 2 == 0,
                                _ => v.index() == 0,
                            }
                    });
                    o[i] = kept.count() as u64 | (row.list.len() as u64) << 32;
                },
            )?;
            let half = if self.in_two { n / 2 } else { n };
            let left = counts.iter().skip(half).map(|c| c >> 32).sum::<u64>();
            one_segment_mut(&mut counts)?
                .iter_mut()
                .for_each(|c| *c &= u64::from(u32::MAX));
            let first = n as u64 + counts.iter().take(half).sum::<u64>();
            let rest = counts.iter().skip(half).sum::<u64>();
            let reached = |least, most| {
                let holds = Holds {
                    least: 8 * least,
                    most: 8 * most,
                };
                let said = [(KEPT, holds)];
                let said: &[_] = if keep == "unsaid" { &[] } else { &said };
                (lanes.checkpoint.reached(said)).map_err(|e| Error::Memory(e.into()))
            };
            let open = reached(first, first + left)?;
            let _first = NodeArray::try_from_fn(memory, KEPT, first as usize, |i| i)?;
            if self.in_two && open {
                reached(first + rest, first + rest)?;
            }
            let _rest = NodeArray::try_from_fn(memory, KEPT, rest as usize, |i| i)?;
            let _spare = NodeArray::try_from_fn(memory, "spare", 8 * n, |i| i)?;
            Ok(Output::column("kept", Column::U64(counts)))
        }
    }
}

/// An operation whose entry declares a representation, as a crate of algorithms declares
/// one: the length of each node's list. Its kernel reads that alone, and no list, in two
/// stages whose holders differ.
#[allow(
    clippy::cast_precision_loss,
    reason = "counts of a test graph far below 2^53"
)]
pub mod rating {
    use everygraph_core::{Memory, NodeArray};
    use everygraph_kernels::edge_map::{Error, Source, all, one_segment_mut};
    use everygraph_kernels::operation::{
        Arg, Args, Building, BuiltValue, Bytes, Category, Column, ColumnSpec, Derived, Entry,
        First, Holder, Kernel, KernelInput, Needs, Output, Param, Pass, ResultColumnType, Returns,
        SUM, Schema, Stage, Times, Work, kind,
    };

    /// The length of each node's list: built in one scan, 8 bytes a node, with as many
    /// again while it is built.
    pub const LENGTHS: Derived = Derived {
        name: "lengths",
        phase: "measuring",
        step: "measure each list",
        holds: "length of each list",
        reused_by: "calls",
        needs: Needs::OUT,
        work: |_| Building {
            holders: vec![Holder::exact(
                "measured lengths",
                Bytes::nodes(16),
                &["lengths", "measuring"],
            )],
            readers: 1,
            passes: vec![Pass::scan("lengths", Times::exactly(1))],
            adds: SUM,
            held: Holder::exact("length of each list", Bytes::nodes(8), &["lengths"]),
        },
        build: &Measure,
    };

    struct Measure;

    impl Kernel<BuiltValue> for Measure {
        fn run<S: Source>(
            &self,
            _: &Args,
            lanes: &KernelInput<'_, '_, '_, S>,
            memory: &Memory,
        ) -> Result<BuiltValue, Error> {
            let n = lanes.out.nodes() as usize;
            let mut measured = NodeArray::try_from_fn(memory, "measuring", n, |_| 0_u64)?;
            lanes.out.scan(
                one_segment_mut(&mut measured)?,
                all,
                |(): &mut (), o, i, row, _| o[i] = row.list.len() as u64,
            )?;
            let lengths = NodeArray::try_from_fn(memory, "lengths", n, |v| measured[v])?;
            let held = lengths.reserved_bytes();
            Ok((Box::new(lengths), held))
        }
    }

    static RATES: [ColumnSpec; 1] = [ColumnSpec::new(
        "rate",
        ResultColumnType::F64,
        "the length of the node's list over the longest",
    )];

    static PARAMS: [Param; 1] = [Param::flag(
        "hoards",
        false,
        "whether it keeps what its first stage holds to its end, which its work does not say",
    )];

    const HOARDS: Arg<kind::Flag> = Arg::new(&PARAMS, "hoards");

    /// Each node's list as a share of the longest: it holds 24 bytes a node to find the
    /// longest, then the 8 of the result.
    pub static RATING: Entry = Entry::new(
        "rating",
        Category::Structure,
        "the length of each list over the longest",
        Returns::Fixed(Schema::nodes(&RATES, First::Highest("rate"))),
        |_, _| Work {
            stages: vec![
                Stage {
                    name: Some("comparing"),
                    step: "find the longest list",
                    holders: vec![Holder::exact("copies", Bytes::nodes(24), &["copies"])],
                    readers: 0,
                    passes: Vec::new(),
                    adds: SUM,
                    left_of_own: None,
                },
                Stage {
                    name: None,
                    step: "rate the lists",
                    holders: vec![Holder::exact("rates", Bytes::nodes(8), &["rates"])],
                    readers: 0,
                    passes: Vec::new(),
                    adds: SUM,
                    left_of_own: None,
                },
            ],
        },
        &Rate,
    )
    .params(&PARAMS)
    .needs(|_, _| Ok(Needs::OUT.own(&[&LENGTHS])));

    struct Rate;

    impl Kernel for Rate {
        fn run<S: Source>(
            &self,
            args: &Args,
            lanes: &KernelInput<'_, '_, '_, S>,
            memory: &Memory,
        ) -> Result<Output, Error> {
            let lengths = lanes.own::<NodeArray<u64>>(&LENGTHS)?;
            let n = lengths.len();
            let copies = NodeArray::try_from_fn(memory, "copies", 3 * n, |i| lengths[i % n])?;
            let longest = copies.iter().fold(1, |a, &b| a.max(b)) as f64;
            let _hoard = args.get(HOARDS).then_some(copies);
            let rates =
                NodeArray::try_from_fn(memory, "rates", n, |v| lengths[v] as f64 / longest)?;
            Ok(Output::column("rate", Column::F64(rates)))
        }
    }
}
