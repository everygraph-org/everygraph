// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A plan as programs read it: the plan document (`docs/ux-contract.md` § 3.6), and the
//! error document of a refusal (§ 6.1), as data. `everygraph-host` writes their words:
//! the reasons of the regime and the read mode, the work of each step, and a refusal's
//! message, why and ways forward, from the keys that say them here (`because`,
//! `read_mode_because`, a step's `how`, a refusal's `cause`); and the text of `explain`
//! (§ 3.4) from the whole document.

pub(super) use everygraph_core::to_f64;
use everygraph_core::{AccessHint, NoDirect, SystemMemory};
use serde_json::{Map, Value, json};

use everygraph_kernels::operation::{
    Call, Counting, Literal, Param, Representation, Times, Type, Value as Arg,
};
use everygraph_kernels::result::regime_name;

use super::{
    Band, Breakdown, CannotRun, Cause, Change, Estimate, GraphFacts, Machine, NamedBudget, Origin,
    Part, Plan, PlanHolder, ReadWhy, Refusal, RefusedAt, Regime, Resident, RunNeeds, Shortfall,
    Stage, StillNeeds, Tier, Unkept, Way, WayNote,
};
use crate::represent::{self, Read};
use crate::weights::{self, BadWeights};

/// The step between two budgets that can be typed (P-14), at `bytes`: one unit of their
/// second significant digit.
fn step(bytes: u64) -> u64 {
    10_u64.pow(bytes.max(1).ilog10().saturating_sub(1))
}

/// A budget rounded up to a value that can be typed (P-14): two significant digits, so
/// it is at most a tenth above the bytes. Two budgets that round to one value are one
/// way forward.
#[must_use]
pub fn rounded(bytes: u64) -> u64 {
    let step = step(bytes);
    bytes.max(1).div_ceil(step).saturating_mul(step)
}

/// Memory that is there, rounded down to a value that can be typed ([`rounded`]): the
/// largest of those values within `bytes`, so a budget of it is never more than there
/// is.
#[must_use]
pub fn rounded_down(bytes: u64) -> u64 {
    bytes / step(bytes) * step(bytes)
}

pub(super) fn origin(o: Origin) -> &'static str {
    match o {
        Origin::Argument => "argument",
        Origin::Graph => "graph",
        Origin::Environment => "environment",
        Origin::Default => "default",
    }
}

/// The `advice` of a phase in a plan document.
fn advice_name(a: AccessHint) -> &'static str {
    match a {
        AccessHint::Sequential => "sequential",
        AccessHint::Random => "random",
        AccessHint::WillNeed => "will_need",
        _ => "normal",
    }
}

/// P-16: a budget of `bytes` above the machine's memory in all, asked for `operation`,
/// which would run on `threads` threads.
pub(super) fn too_much(
    operation: &'static str,
    bytes: u64,
    memory: &SystemMemory,
    threads: usize,
) -> Refusal {
    let free = memory.available();
    let ways = vec![
        // Rounded down, so that it is never more than is free (P-16).
        Way::budget(rounded_down(free), WayNote::Free),
        Way {
            change: Change::Default,
            note: WayNote::Default(memory.default_budget(threads)),
            then: StillNeeds::Nothing,
            needs_bytes: None,
        },
    ];
    let cause = Cause::AboveMachine {
        asked: bytes,
        free,
        default: memory.default_budget(threads),
    };
    let machine = Some(memory.total());
    Refusal::new(
        "UsageError",
        operation,
        cause,
        None,
        machine,
        ways,
        RefusedAt::Before,
    )
}

impl Refusal {
    /// The refusal of `error` for `operation`, for `cause`, with what does not fit,
    /// what the machine has and the ways forward, decided `when`.
    pub(super) fn new(
        error: &'static str,
        operation: &'static str,
        cause: Cause,
        shortfall: Option<Shortfall>,
        machine_memory_bytes: Option<u64>,
        ways_forward: Vec<Way>,
        when: RefusedAt,
    ) -> Self {
        let mut refusal = Self {
            error,
            operation,
            cause,
            column: None,
            columns: Vec::new(),
            shortfall,
            machine_memory_bytes,
            ways_forward,
            when,
            why: String::new(),
        };
        refusal.why = refusal.cause_json().to_string();
        refusal
    }

    /// The run of `plan` found the weights of its column too far apart for its state.
    pub(crate) fn spread(plan: &Plan) -> Self {
        let cannot = CannotRun::BadWeights(BadWeights::TooFarApart);
        Self {
            when: RefusedAt::Checkpoint,
            ..unsupported(&plan.call, &plan.graph, cannot)
        }
    }

    /// A plan that serves a kept result the file does not hold.
    pub(crate) fn not_kept(call: &Call) -> Self {
        let (name, cause) = (call.name(), Cause::NotKept);
        Self::new(
            "Unsupported",
            name,
            cause,
            None,
            None,
            Vec::new(),
            RefusedAt::Before,
        )
    }
}

/// An operation that `graph`, or this version, cannot run, with the ways forward that its
/// entry declares, or the columns that it can read give.
pub(super) fn unsupported(call: &Call, graph: &GraphFacts, cannot: CannotRun) -> Refusal {
    let with = |set, note| Way {
        change: Change::Parameters(set),
        note,
        then: StillNeeds::Nothing,
        needs_bytes: None,
    };
    let instead = |set: &[(&'static str, Literal)], gives| {
        let set = set.iter().map(|&(name, value)| (name, value.into()));
        with(set.collect(), WayNote::Gives(gives))
    };
    let unweighted = || {
        let weighs = call
            .needs(graph.directed)
            .is_ok_and(|n| weights::weighs(&n));
        let gives = if weighs {
            "each pair weighs 1"
        } else {
            "no column is read"
        };
        instead(&[("weight", Literal::Choice("pairs"))], gives)
    };
    let mut ways = Vec::new();
    let mut columns = Vec::new();
    match cannot {
        CannotRun::Declared(u) if !u.instead.is_empty() => ways.push(instead(u.instead, u.gives)),
        CannotRun::BadWeights(bad) => {
            // The 64-bit state holds weights much farther apart, and keeps them.
            let low = call.args().value("precision") == Some(&Arg::Choice("low"));
            if bad == BadWeights::TooFarApart && low {
                ways.push(instead(
                    &[("precision", Literal::Choice("full"))],
                    "64-bit state, which holds weights farther apart",
                ));
            }
            ways.push(unweighted());
        }
        CannotRun::NoProperty => {
            columns = weights::others(call, graph);
            let mut args = call.args().iter();
            let named = args.find(|(_, v)| matches!(v, Arg::Text(_)));
            if let (Some((p, _)), Some(nearest)) = (named, columns.first())
                // The value of a document that is a choice is not a column of that name.
                && !matches!(p.ty, Type::Choice(choices) if choices.contains(&&**nearest))
            {
                let set = vec![(p.name, Arg::Text(nearest.clone()))];
                ways.push(with(set, WayNote::None));
            } else {
                ways.push(unweighted());
            }
        }
        _ => {}
    }
    let error = match cannot {
        CannotRun::BadWeights(_) => "InvalidInput",
        _ => "Unsupported",
    };
    let (name, cause) = (call.name(), Cause::Cannot(cannot));
    let of_column = matches!(cannot, CannotRun::NoProperty | CannotRun::BadWeights(_));
    let column = call.args().column().filter(|_| of_column);
    let mut refusal = Refusal {
        column: column.map(str::to_owned),
        columns,
        ..Refusal::new(error, name, cause, None, None, ways, RefusedAt::Before)
    };
    refusal.why = refusal.cause_json().to_string();
    refusal
}

/// The holders P-13 names of `stage`: its two largest, with `outside` the memory outside
/// the ledger, each at what it holds until the next count.
pub(super) fn largest(stage: &Stage, outside: bool) -> Vec<Part> {
    let (reserve, ledger) = stage
        .holders
        .split_last()
        .map_or((None, &[][..]), |(r, l)| (Some(r), l));
    let mut largest: Vec<&PlanHolder> = ledger.iter().collect();
    largest.sort_by_key(|h| std::cmp::Reverse(h.counting()));
    largest.truncate(2);
    largest.extend(reserve.filter(|_| outside));
    largest
        .into_iter()
        .map(|h| Part {
            name: h.name,
            bytes: h.counting(),
            each: h.each,
        })
        .collect()
}

/// P-13: the plan `full`, on the threads the call would take, does not fit its budget,
/// nor does `least`, the same call on the fewest threads; or at its checkpoint, `least`,
/// the plan of what the run counted, does not fit on the fewest, and `full` is that plan
/// on the threads the call would take. With a count ahead, what a plan holds until there
/// is what does not fit. `any`, for a run whose counts change from run to run, is what is
/// enough for any run of its call: what `least` needs is then of this run alone. `on` plans
/// another call as `least` was planned: a lighter value of a parameter is offered when its plan
/// fits.
pub(super) fn refusal(
    full: &Plan,
    least: &Plan,
    any: Option<u64>,
    on: &dyn Fn(&Call) -> Plan,
) -> Refusal {
    let cost = &full.cost;
    let call = &full.call;
    let machine = full.machine.memory.map(|m| m.total());
    let fits_machine = |bytes| machine.is_none_or(|m| bytes <= m);
    let checkpoint = full.request.counted.is_some();
    let counting = (call.counting()).filter(|_| least.open() && least.bounded());
    // What is enough, where no budget is known to be the smallest.
    let enough = any.or_else(|| counting.map(|_| least.peak_bytes()));
    // At its checkpoint the run needs what it counted, on the fewest threads.
    let refused = if checkpoint { least } else { full };
    let mut ways = Vec::new();
    let mut smallest = None;
    let least_bytes = if !least.bounded() {
        // Without a bound, the peak is the least the run needs, not a budget that works.
        let unbounded = StillNeeds::Unbounded(cost.unknown.map(|(name, _)| name));
        let peak = least.peak_bytes();
        ways.push(Way::budget(peak, WayNote::Least(None)).then(unbounded));
        peak
    } else if let Some(enough) = enough {
        let left = (counting.and_then(|c| c.then)).filter(|_| checkpoint && any.is_none());
        let at_least = least.counting_bytes();
        ways = between(at_least, Some(enough), left, &fits_machine);
        at_least
    } else {
        // The smallest budget that works, whether this machine has it or not.
        let (fewest, all) = (least.peak_bytes(), full.peak_bytes());
        smallest = Some(fewest);
        let on = (rounded(fewest) != rounded(all)).then_some(least.threads.get());
        let note = WayNote::Smallest {
            counted: checkpoint,
            threads: on,
        };
        if !fits_machine(fewest) {
            ways.push(Way::machine(fewest, WayNote::None));
        } else {
            ways.push(Way::budget(fewest, note));
            if on.is_some() && fits_machine(all) {
                ways.push(Way::budget(all, WayNote::ForAll(full.threads.get())));
            }
        }
        fewest
    };
    for p in call.entry().params {
        let Some((value, note)) = p.lighter else {
            continue;
        };
        let Ok(lighter) = call.with(p.name, Arg::from(value)) else {
            continue;
        };
        if call.args().value(p.name) == Some(&Arg::from(value)) {
            continue;
        }
        let needs = on(&lighter).peak_bytes();
        if needs <= full.budget {
            ways.push(Way {
                change: Change::Lighter(p.name, value),
                note: WayNote::Gives(note),
                then: StillNeeds::Nothing,
                needs_bytes: Some(needs),
            });
        }
    }
    let shortfall = Shortfall {
        needs_bytes: refused.counting_bytes(),
        at_most_bytes: any.or_else(|| counting.map(|_| refused.peak_bytes())),
        threads: full.threads.get(),
        parts: (!checkpoint).then(|| full.parts()),
        named: match (checkpoint, any, counting) {
            (true, Some(_), _) => Some(NamedBudget::ThisRun),
            (true, None, Some(_)) => Some(NamedBudget::FirstCount),
            _ => None,
        },
        counting,
        on_disk: !cost.held.iter().any(|h| {
            h.holder.planned() > 0
                && represent::derived(h.rep).is_some_and(|d| matches!(d.read, Read::Lists(_)))
        }),
        budget_bytes: full.budget,
        elsewhere_bytes: None,
        free_bytes: free_for_none(full.machine.memory, full.budget, full.budget_from),
        smallest_budget_bytes: smallest,
        beyond_machine: !fits_machine(least_bytes),
        nodes: cost.nodes,
        bytes_each: full.held_state() / cost.nodes.max(1),
    };
    Refusal::new(
        "InsufficientBudget",
        call.name(),
        Cause::Budget,
        Some(shortfall),
        machine,
        ways,
        if checkpoint {
            RefusedAt::Checkpoint
        } else {
            RefusedAt::Before
        },
    )
}

/// The ways forward where the smallest budget that works is between two (P-22), on a machine
/// that has what `fits` says. The most is `enough` for sure, where it is known, and comes first;
/// the least gets the run to its next count, or got one run to its end. `left` is what is still to
/// be counted, as [`WayNote::Enough`] has it.
pub(super) fn between(
    at_least: u64,
    enough: Option<u64>,
    left: Option<&'static str>,
    fits: &dyn Fn(u64) -> bool,
) -> Vec<Way> {
    let way = if fits(at_least) {
        Way::budget
    } else {
        Way::machine
    };
    let enough = enough.filter(|&enough| fits(enough) || !fits(at_least));
    let mut ways = Vec::from_iter(enough.map(|enough| way(enough, WayNote::Enough(left))));
    if enough.is_none_or(|enough| rounded(at_least) != rounded(enough)) {
        ways.push(way(at_least, WayNote::AtLeast(left)));
    }
    ways
}

/// The memory free on a machine of `memory`, when a `budget` that comes `from` the default is
/// 0: less is free than the reserve of the process (P-11).
pub(super) fn free_for_none(
    memory: Option<SystemMemory>,
    budget: u64,
    from: Origin,
) -> Option<u64> {
    let none = budget == 0 && from == Origin::Default;
    memory.filter(|_| none).map(|m| m.available())
}

/// The value of a parameter, as a way forward holds it.
fn value(v: &Arg) -> Value {
    match v {
        Arg::Bool(b) => json!(b),
        Arg::Choice(c) => json!(c),
        Arg::Count(x) | Arg::Node(x) => json!(x),
        // A document says that a set was given, and never the numbers of its nodes.
        Arg::Nodes(_) => json!(true),
        Arg::Int(x) => json!(x),
        Arg::Real(x) => json!(x),
        Arg::Text(x) => json!(x),
        Arg::Unset => Value::Null,
    }
}

/// The `kind` and the further keys of a document's object.
fn kind(name: &str, keys: &[(&str, Value)]) -> Value {
    let mut object = Map::new();
    object.insert("kind".to_owned(), json!(name));
    for (key, value) in keys {
        object.insert((*key).to_owned(), value.clone());
    }
    Value::Object(object)
}

impl Way {
    /// A way forward in a document's `cause` (§ 6.1).
    fn document(&self) -> Value {
        let change = match &self.change {
            Change::Budget { memory, threads } => {
                let mut keys = Vec::new();
                keys.extend(memory.map(|m| ("memory_bytes", json!(m))));
                keys.extend(threads.map(|t| ("threads", json!(t.get()))));
                kind("budget", &keys)
            }
            Change::Machine(bytes) => kind("machine", &[("memory_bytes", json!(bytes))]),
            Change::Default => kind("default", &[]),
            Change::ScratchOnDisk => kind("scratch_on_disk", &[]),
            Change::Later => kind("later", &[]),
            Change::Lighter(name, lighter) => kind(
                "lighter",
                &[
                    ("parameter", json!(name)),
                    ("value", value(&(*lighter).into())),
                ],
            ),
            Change::Parameters(set) => {
                let set: Map<String, Value> = set
                    .iter()
                    .map(|(name, v)| ((*name).to_owned(), value(v)))
                    .collect();
                kind("parameters", &[("parameters", Value::Object(set))])
            }
        };
        let note = match self.note {
            WayNote::None => kind("none", &[]),
            WayNote::Free => kind("free", &[]),
            WayNote::Default(b) => kind("default", &[("bytes", json!(b))]),
            WayNote::Least(t) => kind(
                "least",
                &t.map(|t| ("threads", json!(t)))
                    .into_iter()
                    .collect::<Vec<_>>(),
            ),
            WayNote::LeastForAll(t) => kind("least_for_all", &[("threads", json!(t))]),
            WayNote::Smallest { counted, threads } => {
                let mut keys = vec![("counted", json!(counted))];
                keys.extend(threads.map(|t| ("threads", json!(t))));
                kind("smallest", &keys)
            }
            WayNote::Opens(run) => {
                let run = match run {
                    RunNeeds::More => "more",
                    RunNeeds::This => "this",
                    RunNeeds::Less => "less",
                };
                kind("opens", &[("run_needs", json!(run))])
            }
            WayNote::HoldsNodes => kind("holds_nodes", &[]),
            WayNote::AtLeastToOpen => kind("at_least_to_open", &[]),
            WayNote::Enough(left) => kind("enough", &[("then", json!(left))]),
            WayNote::AtLeast(left) => kind("at_least", &[("then", json!(left))]),
            WayNote::ForAll(t) => kind("for_all", &[("threads", json!(t))]),
            WayNote::Gives(words) => kind("gives", &[("words", json!(words))]),
        };
        let mut way = json!({"change": change, "note": note});
        let then = match self.then {
            StillNeeds::Nothing => None,
            StillNeeds::Unbounded(holder) => Some(kind("unbounded", &[("holder", json!(holder))])),
            StillNeeds::PerNode => Some(kind("per_node", &[])),
            StillNeeds::InAdjacency => Some(kind("in_adjacency", &[])),
        };
        if let Some(then) = then {
            way["then"] = then;
        }
        if let Some(b) = self.needs_bytes {
            way["needs_bytes"] = json!(b);
        }
        way
    }
}

/// What a kernel counts at its checkpoint, in its words: the `checkpoint` of a plan and of
/// a refusal's `cause`.
fn counting_json(counting: &Counting) -> Value {
    let mut words = json!({"counts": counting.first});
    if let Some(then) = counting.then {
        words["then"] = json!(then);
    }
    words
}

/// What a plan needs, in a document's `cause` (§ 6.1).
fn parts_json(parts: &Breakdown) -> Value {
    match parts {
        Breakdown::PerNode { bytes, with } => {
            let with = with
                .and_then(represent::derived)
                .map_or(Value::Null, |d| json!(d.name));
            json!({"state_bytes": bytes, "with": with})
        }
        Breakdown::Holders(holders) => {
            let holders: Vec<Value> = holders
                .iter()
                .map(|p| {
                    let mut part = json!({"name": p.name, "bytes": p.bytes});
                    if let Some((count, each)) = p.each {
                        part["count"] = json!(count);
                        part["each_bytes"] = json!(each);
                    }
                    part
                })
                .collect();
            json!({"holders": holders})
        }
    }
}

impl Refusal {
    /// The error document (ux-contract § 6.1, `urn:everygraph:schema:error:1`) without
    /// the keys `everygraph-host` writes: `message`, `why`, `ways_forward`, and the
    /// `reason` of an operation the planner cannot run.
    #[must_use]
    pub fn to_json(&self) -> String {
        self.document().to_string()
    }

    pub(super) fn document(&self) -> Value {
        let mut doc = json!({"schema": 1, "error": self.error});
        let fields = doc.as_object_mut().expect("an object");
        let mut put = |key: &str, value: Value| {
            fields.insert(key.to_owned(), value);
        };
        if let Some(s) = &self.shortfall {
            put("step", json!(self.operation));
            put("needs_bytes", json!(s.needs_bytes));
            put("budget_bytes", json!(s.budget_bytes));
            put("smallest_budget_bytes", json!(s.smallest_budget_bytes));
            // Absent, a refusal came before any work (M-5).
            if self.when == RefusedAt::Checkpoint {
                put("when", json!("checkpoint"));
            }
            put(
                "arithmetic",
                json!({"count": s.nodes, "unit": "nodes", "bytes_each": s.bytes_each}),
            );
        }
        if self.error == "Unsupported" {
            put("operation", json!(self.operation));
            // An entry's reason is its own words; the planner's are the host's.
            if let Cause::Cannot(CannotRun::Declared(u)) = self.cause {
                put("reason", json!(u.reason));
            }
        }
        if let Some(column) = &self.column {
            put("column", json!(column));
        }
        if let Some(m) = self.machine_memory_bytes {
            put("machine_memory_bytes", json!(m));
        }
        put("cause", self.cause_json());
        put("changed", json!(false));
        doc
    }

    /// The document's `cause`: why, with the figures its words need, and the ways
    /// forward.
    fn cause_json(&self) -> Value {
        let mut cause = match self.cause {
            Cause::Budget => {
                let mut cause = json!({"code": "budget"});
                if let Some(s) = &self.shortfall {
                    cause["threads"] = json!(s.threads);
                    if let Some(parts) = &s.parts {
                        cause["parts"] = parts_json(parts);
                    }
                    if let Some(named) = s.named {
                        cause["named"] = json!(match named {
                            NamedBudget::Opening => "opening",
                            NamedBudget::Nodes => "nodes",
                            NamedBudget::Input => "input",
                            NamedBudget::Exact => "exact",
                            NamedBudget::OutAdjacency => "out_adjacency",
                            NamedBudget::Identifiers => "identifiers",
                            NamedBudget::FirstCount => "first_count",
                            NamedBudget::ThisRun => "this_run",
                        });
                    }
                    if let Some(at_most) = s.at_most_bytes {
                        cause["at_most_bytes"] = json!(at_most);
                    }
                    if let Some(counting) = &s.counting {
                        cause["checkpoint"] = counting_json(counting);
                    }
                    if let Some(held) = s.elsewhere_bytes {
                        cause["elsewhere"] = json!({
                            "held_bytes": held,
                            "process_budget_bytes": held.saturating_add(s.budget_bytes),
                        });
                    }
                    if let Some(free) = s.free_bytes {
                        cause["free_bytes"] = json!(free);
                    }
                    cause["on_disk"] = json!(s.on_disk);
                    cause["beyond_machine"] = json!(s.beyond_machine);
                }
                cause
            }
            Cause::AboveMachine {
                asked,
                free,
                default,
            } => json!({
                "code": "above_machine",
                "asked_bytes": asked,
                "free_bytes": free,
                "default_bytes": default,
            }),
            Cause::Cannot(c) => {
                let mut cause = json!({"code": "cannot", "cannot": c.code()});
                if c == CannotRun::NoProperty {
                    cause["columns"] = json!(self.columns);
                }
                cause
            }
            Cause::NotKept => json!({"code": "not_kept"}),
        };
        let ways: Vec<Value> = self.ways_forward.iter().map(Way::document).collect();
        cause["ways"] = Value::Array(ways);
        cause
    }
}

pub(super) fn estimate(e: Estimate) -> Value {
    json!({"value": e.value, "low": e.low, "high": e.high, "basis": e.basis})
}

/// The `machine` object of a plan document. A value the platform does not report is
/// absent, never 0 (§ 3.6).
pub(super) fn machine_json(m: &Machine) -> Value {
    let mut machine = json!({
        "cores": m.cores.get(),
        "hardware_threads": m.hardware_threads.get(),
    });
    if let Some(x) = m.memory {
        machine["memory_bytes"] = json!(x.total());
        machine["memory_free_bytes"] = json!(x.available());
    }
    machine["memory_limit_bytes"] = json!(m.memory.and_then(|x| x.limit));
    machine
}

/// The `stages` of a plan document: each stage's name and totals, in order.
pub(super) fn stages_json(stages: &[Stage]) -> Value {
    stages
        .iter()
        .map(|s| json!({"name": s.name, "bytes": s.bytes, "counting_bytes": s.counting}))
        .collect()
}

/// The `holders` of a plan document: each holder of each stage, stage by stage.
pub(super) fn holders_json(stages: &[Stage]) -> Value {
    stages
        .iter()
        .flat_map(|s| {
            s.holders.iter().map(|h| {
                let mut holder = json!({
                    "name": h.name,
                    "stage": s.name,
                    "least_bytes": h.least,
                    "most_bytes": h.most,
                    "elastic": h.elastic,
                    "reclaimable": h.reclaimable,
                    "counted": h.counted,
                });
                if let Some((count, each)) = h.each {
                    holder["count"] = json!(count);
                    holder["each_bytes"] = json!(each);
                }
                holder
            })
        })
        .collect()
}

fn bytes(b: u64, basis: &str) -> Value {
    json!({"value": b, "low": b, "high": b, "basis": basis})
}

/// How a stage that makes `passes` over the edges works.
fn times(passes: Times) -> Value {
    match passes {
        Times::Between(low, high) => json!({"code": "passes", "low": low, "high": high}),
        Times::Open(words) => json!({"code": "open", "words": words}),
    }
}

/// One row of the step table: what, where, the memory it holds, and what says its
/// work (`how`).
struct Step {
    what: &'static str,
    place: &'static str,
    memory: Option<u64>,
    how: Value,
}

impl Plan {
    /// The state the kernel holds at the most, with the pages its arrays are rounded to:
    /// the first step, without the representations it reads.
    fn state_bytes(&self) -> u64 {
        let stage = self.cost.largest();
        stage.bytes() - stage.held_bytes()
    }

    /// The state of P-13's arithmetic, until the next count: with the representations the
    /// run holds, or the kept result it reads.
    fn held_state(&self) -> u64 {
        if self.graph.kept {
            self.peak_bytes()
        } else {
            self.cost.counting_bytes()
        }
    }

    /// The holders of the kernel's state at its most: its own, and the representations that
    /// its entry declares, which are state of its calls. The forms of the lists it holds
    /// are not.
    fn state(&self) -> impl Iterator<Item = &PlanHolder> {
        let stage = self.cost.largest();
        let own = (self.cost.held.iter())
            .filter(|h| matches!(h.rep, Representation::Own(_)) && stage.held.contains(&h.holder));
        stage.state.iter().chain(own.map(|h| &h.holder))
    }

    /// Whether the kernel's state grows with the nodes alone, so that `nodes × bytes`
    /// says what it is.
    fn per_node(&self) -> bool {
        self.graph.kept || self.state().all(|h| h.per_node)
    }

    /// Whether the kernel's holders that grow with the entries or the threads hold at
    /// most half of its state until the next count.
    fn mostly_per_node(&self) -> bool {
        let held = |per_node: bool| -> u64 {
            let holders = self.state().filter(|h| h.per_node == per_node);
            holders.map(PlanHolder::counting).sum()
        };
        self.graph.kept || held(false) <= held(true)
    }

    /// What the plan needs, in the terms of P-13: the per-node state with its arithmetic,
    /// and the rest; or where the state grows mostly with the entries or the threads, or
    /// the peak is after the run, where the state is free, the two largest holders of the
    /// peak with their counts, and the rest. With a count ahead, all of it until there.
    pub(super) fn parts(&self) -> Breakdown {
        let peak = self.counting_bytes();
        let stage = self.stages.iter().find(|s| s.counting == peak);
        if self.mostly_per_node() && stage.is_none_or(|s| s.name != super::RESULT) {
            // The last form of the lists it holds: what those before it were built for.
            let mut held = (self.cost.held.iter().rev()).filter(|h| h.holder.planned() > 0);
            let with = held.find(|h| !matches!(h.rep, Representation::Own(_)));
            return Breakdown::PerNode {
                bytes: self.held_state(),
                with: with.map(|h| h.rep),
            };
        }
        Breakdown::Holders(stage.map_or_else(Vec::new, |s| largest(s, false)))
    }

    fn steps(&self) -> Vec<Step> {
        let cost = &self.cost;
        if self.graph.kept {
            return vec![Step {
                what: "read the kept result",
                place: "memory",
                memory: Some(cost.output),
                how: Value::Null,
            }];
        }
        let mut steps = vec![Step {
            what: "keep per-node state",
            place: "memory",
            memory: Some(self.state_bytes()),
            how: match self.unbounded() {
                Some((name, _)) => json!({"code": "unbounded", "holder": name}),
                None if cost.more() > 0 => json!({
                    "code": "grows",
                    "more_bytes": cost.more(),
                    "scratch_bytes": cost.scratch,
                }),
                None => Value::Null,
            },
        }];
        for h in cost.held.iter().filter(|h| h.holder.planned() > 0) {
            let kept = represent::kept(h.rep);
            let build = cost.builds.iter().find(|b| b.rep == h.rep);
            steps.push(Step {
                what: kept.step,
                place: "memory",
                memory: Some(h.holder.planned()),
                how: match build {
                    Some(b) if !h.kept => times(b.stage.passes),
                    Some(_) => json!({"code": "built", "for": kept.reused_by}),
                    None => json!({"code": "held", "for": kept.reused_by}),
                },
            });
        }
        let on_disk = self.regime != Regime::InMemory && self.tier == Tier::Compressed;
        steps.extend(cost.stages.iter().map(|s| Step {
            what: s.step,
            place: if on_disk && s.passes != Times::exactly(0) {
                "edges from disk"
            } else {
                "memory"
            },
            memory: Some(s.buffers),
            how: times(s.passes),
        }));
        if self.stored() {
            steps.push(Step {
                what: "write the result",
                place: "disk",
                memory: None,
                how: Value::Null,
            });
        }
        steps
    }

    /// Whether the budget is the default of a machine that reports no memory figure: the
    /// smallest that fits (P-11).
    fn smallest_default(&self) -> bool {
        self.budget_from == Origin::Default && self.machine.memory.is_none()
    }

    /// Why the regime is what it is (P-6): `regime.because`.
    fn because(&self) -> Value {
        match (self.regime, self.resident) {
            _ if self.request.force.regime.is_some() => json!({"code": "forced"}),
            (Regime::Streamed | Regime::Mapped, _) if self.smallest_default() => {
                json!({"code": "no_figure"})
            }
            (Regime::InMemory, Resident::Budget) => json!({"code": "fits"}),
            (Regime::InMemory, Resident::Cached) => json!({"code": "cached"}),
            (Regime::InMemory, Resident::Kept(free)) => {
                json!({"code": "cache_keeps", "bytes": free})
            }
            _ if self.ratio() >= 1.0 => json!({"code": "ratio"}),
            // What the state leaves of the budget: until its checkpoint, for a plan
            // admitted to it, whose peak after is not known yet.
            _ => {
                let held = match self.band() {
                    Band::Checkpoint => self.counting_bytes(),
                    _ => self.peak_bytes(),
                };
                json!({"code": "ratio", "bytes": self.budget.saturating_sub(held)})
            }
        }
    }

    /// Why the run reads the edges in its read mode: `regime.read_mode_because`.
    fn read_because(&self) -> Value {
        let (code, bytes) = match self.read_why {
            ReadWhy::Map => ("map", None),
            ReadWhy::Memory => ("memory", None),
            ReadWhy::Forced => ("forced", None),
            ReadWhy::Cached(bytes) => ("cached", Some(bytes)),
            ReadWhy::Fits(free) => ("fits", Some(free)),
            ReadWhy::TooSmall(free) => ("too_small", Some(free)),
            ReadWhy::Budget(lacks) => ("budget", Some(lacks)),
            ReadWhy::Unknown => ("unknown", None),
            ReadWhy::NoDirect(NoDirect::Platform) => ("platform", None),
            ReadWhy::NoDirect(NoDirect::MemoryBacked) => ("memory_backed", None),
            ReadWhy::NoDirect(NoDirect::Refused) => ("refused", None),
            ReadWhy::NoDirect(NoDirect::Unopened) => ("unopened", None),
        };
        let mut because = json!({"code": code});
        if let Some(b) = bytes {
            because["bytes"] = json!(b);
        }
        because
    }

    /// The peak as an estimate (§ 3.6): what the plan counts; at the least, what the run
    /// needs at the least; at the high end, what it can reach, which the ledger keeps
    /// within the budget when that is more than the plan counts. A plan admitted to its
    /// checkpoint counts more than the budget: its run holds the budget at most.
    fn peak_estimate(&self) -> Value {
        let peak = match self.band() {
            Band::Checkpoint => self.budget,
            _ => self.peak_bytes(),
        };
        let high = self
            .high_bytes()
            .unwrap_or(u64::MAX)
            .min(self.budget)
            .max(peak);
        json!({"value": peak, "low": self.least_bytes(), "high": high, "basis": "model"})
    }

    fn ratio(&self) -> f64 {
        to_f64(self.cost.data) / to_f64(self.budget.max(1))
    }

    /// The parameters set away from their defaults, in the order of `parameters`: the
    /// entry's flag, and each parameter a call must give or gives another value than its
    /// default. The default of the weight of a pair is that of a user's call
    /// ([`Param::weight_of`]), not that of the entry, which reads no weights.
    fn given(&self) -> Vec<&'static str> {
        let flag = self.call.entry().flag;
        let mut columns = self.graph.hints.pairs.iter();
        let declared = columns.find(|c| c.declared).map(|c| c.name.as_str());
        let default = |p: &Param| match p.default {
            _ if p.column => Some(p.weight_of(declared)),
            default => default.map(Arg::from),
        };
        let away = (self.call.args().iter())
            .filter(|(p, v)| !matches!(v, Arg::Unset) && default(p).as_ref() != Some(*v));
        let names: Vec<&str> = flag.into_iter().chain(away.map(|(p, _)| p.name)).collect();
        self.call
            .parameters()
            .into_iter()
            .map(|(name, _)| name)
            .filter(|name| names.contains(name))
            .collect()
    }

    /// The choices the caller forced, by their names in the plan.
    fn forced(&self) -> Vec<&'static str> {
        let f = &self.request.force;
        [
            ("regime", f.regime.is_some()),
            ("tier", f.tier.is_some()),
            ("advice", f.advice.is_some()),
            ("threads", f.threads.is_some()),
            ("read_mode", f.read_mode.is_some()),
        ]
        .into_iter()
        .filter_map(|(name, set)| set.then_some(name))
        .collect()
    }

    fn parameters(&self) -> Value {
        let mut p = serde_json::Map::new();
        for (name, value) in self.call.parameters() {
            let v = match (value.parse::<u64>(), value.parse::<f64>()) {
                (Ok(i), _) => json!(i),
                (_, Ok(x)) => json!(x),
                _ => json!(value),
            };
            p.insert(name.to_owned(), v);
        }
        Value::Object(p)
    }

    /// The plan document (ux-contract § 3.6, `urn:everygraph:schema:plan:1`) without the
    /// keys `everygraph-host` writes: `regime.reason`, `regime.read_mode_reason`,
    /// `regime.read_again.reason`, each step's `work`, and the words of the refusal
    /// ([`Refusal::to_json`]).
    #[must_use]
    pub fn to_json(&self) -> String {
        let m = &self.machine;
        let memory = m.memory;
        let storage = m.storage;
        let free_disk = storage.map(|s| s.free_bytes);
        let g = &self.graph;
        let steps: Vec<Value> = self
            .steps()
            .into_iter()
            .map(|s| json!({"step": s.what, "where": s.place, "memory_bytes": s.memory, "how": s.how}))
            .collect();
        let phases: Vec<Value> = self
            .phases
            .iter()
            .map(|p| {
                let mut phase = json!({
                    "name": p.name,
                    "kept": p.kept,
                    "regime": regime_name(self.regime),
                    "advice": advice_name(p.advice),
                });
                if let Some(e) = p.bytes_read {
                    phase["bytes_read"] = estimate(e);
                }
                phase
            })
            .collect();
        let mut output = if self.stored() {
            json!({"path": g.path, "kind": "result"})
        } else {
            json!({"path": null, "kind": "none"})
        };
        if let (true, Some(free)) = (self.keeps(), free_disk) {
            output["free_bytes"] = json!(free);
        }
        if let Some(unkept) = self.unkept() {
            let needs = self.cost.room;
            output["unkept"] = match unkept {
                Unkept::ReadOnly => json!({"code": "read_only", "needs_bytes": needs}),
                Unkept::NoRoom(free) => {
                    json!({"code": "no_room", "needs_bytes": needs, "available_bytes": free})
                }
            };
        }
        // Scratch goes beside the graph file (`docs/api-sketch.md` § 2.4).
        let scratch_dir = g
            .path
            .as_deref()
            .and_then(|p| p.rsplit_once(['/', '\\']))
            .map_or(".", |(dir, _)| if dir.is_empty() { "/" } else { dir });
        let mut doc = json!({
            "schema": 1,
            "operation": self.call.name(),
            "parameters": self.parameters(),
            "given": self.given(),
            "forced": self.forced(),
            "input": null,
            "graph": {
                "path": g.path,
                "bytes": g.bytes,
                "nodes": g.nodes,
                "edges": g.edges,
                "directed": g.directed,
                "hints": {
                    "largest_component": g.hints.largest_component.as_ref().map(|h| json!({
                        "nodes": h.value,
                        "share": to_f64(h.value) / to_f64(u64::from(g.nodes).max(1)),
                        "from": h.from,
                    })),
                    "levels": g.hints.levels.as_ref().map(|h| json!({"value": h.value, "from": h.from})),
                },
            },
            "detected": null,
            "machine": machine_json(m),
            "budget": {
                "memory_bytes": self.budget,
                "memory_from": origin(self.budget_from),
                "above_free": memory.is_some_and(|x| self.budget > x.available()),
                "threads": self.threads.get(),
                "threads_from": origin(self.threads_from),
            },
            "regime": {
                "name": regime_name(self.regime),
                "because": self.because(),
                "working_bytes": self.cost.data,
                "ratio": self.ratio(),
                "read_mode": self.read_mode.name(),
                "read_mode_because": self.read_because(),
                // A resident share is chosen at a pass boundary (#434).
                "resident_share": 0,
                "resident": match self.resident {
                    Resident::Budget => "budget",
                    Resident::Cached | Resident::Kept(_) => "page_cache",
                },
                "window_bytes": self.window,
            },
            "holders": holders_json(&self.stages),
            "stages": stages_json(&self.stages),
            "state": {
                "bytes": self.state_bytes(),
                "per_node": self.per_node(),
            },
            "steps": steps,
            "phases": phases,
            "estimate": {
                "peak_memory_bytes": self.peak_estimate(),
                "scratch_bytes": if self.cost.scratch == 0 {
                    bytes(0, "exact")
                } else {
                    json!({"value": self.cost.scratch, "low": 0, "high": self.cost.scratch, "basis": "model"})
                },
                "output_bytes": bytes(if self.stored() { self.cost.output } else { 0 }, "model"),
            },
            "scratch": {
                "path": scratch_dir,
                "from": "default",
                "memory_backed": storage.is_some_and(|s| s.memory_backed),
            },
            "output": output,
            "fits": self.fits(),
            "refusal": self.refusal.as_ref().map(Refusal::document),
            "measured": super::measured::document(self.measured.as_ref()),
        });
        if let Some(free) = free_disk {
            doc["scratch"]["free_bytes"] = json!(free);
        }
        if let Some(again) = self.read_again() {
            doc["regime"]["read_again"] = json!({
                "holds_bytes": again.holds,
                "edges_bytes": again.edges,
                "free_bytes": again.free,
                "missing_bytes": again.missing,
            });
            if let Some(p) = again.passes {
                let passes = json!({"low": p.low, "high": p.high, "bytes": p.bytes});
                doc["regime"]["read_again"]["passes"] = passes;
            }
        }
        // What a run admitted to its checkpoint counts there.
        if let (Band::Checkpoint, Some(counting)) = (self.band(), self.call.counting()) {
            doc["checkpoint"] = counting_json(&counting);
        }
        doc.to_string()
    }
}
