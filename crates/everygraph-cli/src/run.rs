// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `everygraph run NAME GRAPH`, `everygraph explain NAME GRAPH` and `everygraph query NAME GRAPH
//! NODE` (`docs/api-sketch.md` § 5.1–5.3): an operation of the registry on the whole graph, or
//! about the nodes given, with the subcommands and options of `crate::operations`. Each call goes the way of
//! Python's (`everygraph_host`): the graph is opened in the process's ledger, the call
//! is planned by the engine, admitted with all its memory before any work, and carried
//! out by `run::execute`, which serves a result kept in the graph file or computes it;
//! a result computed on the whole graph is kept there after (§ 2.8). With `--dry-run`,
//! and for `explain`, the plan is the result.
//!
//! The table goes to standard output — aligned on a terminal, tab-separated when
//! piped — or, with `--out`, to a file; with `--json`, the result document.

use std::fs::File;
use std::io::{self, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use clap::{ArgMatches, Command, FromArgMatches};
use everygraph_core::NodeId;
use everygraph_core::{Budget, ByteSource, Memory, untracked};
use everygraph_engine::CallError;
use everygraph_engine::planner::{
    self, Before, Cause, Fixed, Keep, Machine, Origin, Plan, Refusal, Request,
};
use everygraph_engine::run::{self, Call, Follow, RunError, Table};
use everygraph_format::container::{Container, Section};
use everygraph_host::budget;
use everygraph_host::build::directory;
use everygraph_host::explain::{explain, weighted_by};
use everygraph_host::message::{self, AtCounts, Kept, Warning, Way};
use everygraph_host::render::{Event, MadeReport, Surface};
use everygraph_host::table::{IdForm, Nodes};
use everygraph_host::text::printable;
use everygraph_host::{DataParts, GraphFile, Opens, PlanError};
use everygraph_ingest::graph::Recorded;
use everygraph_ingest::ids::{DictionaryError, Found};
use everygraph_ingest::native;
use everygraph_io::{CallClock, MmapSource};
use everygraph_kernels::edge_map::Error;
use everygraph_kernels::operation::{
    self, ArgError, Cut, LIMIT, Literal, NodeList, Representation, Shape, Truncated, Type,
    Value as Arg,
};
use everygraph_kernels::result::{Column, Domain, EdgeNames, First, Schema, is_valid};
use serde_json::{Value, json};

use crate::args::{Common, Planned, Queried, Threads};
use crate::facts::{fact_json, facts_text, summary_json};
use crate::failure::{self, Failure};
use crate::graph;
use crate::machine::{Budgeted, Limits, RanOn};
use crate::node_set::{self, Unknown};
use crate::operations::{self, Names, ParsedCall, Verb, Weight, dashed};
use crate::output::{self, Pipe};
use crate::progress::{self, Lines, Phase, SharedNow};
use crate::render::{WIDTH, count, counted, size};
use crate::stop;
use crate::table::{self, Rows, SHOWN, Shown};

/// What was asked of `run` or `explain`.
#[derive(Debug)]
pub(crate) struct Args {
    asked: ParsedCall,
    graph: PathBuf,
    top: Option<usize>,
    by: Option<String>,
    node_type: Option<String>,
    dry_run: bool,
    on: Threads,
    common: Common,
}

/// `everygraph run NAME …`.
#[derive(Debug)]
pub(crate) struct RunArgs(pub(crate) Args);

/// `everygraph explain NAME …`.
#[derive(Debug)]
pub(crate) struct ExplainArgs(pub(crate) Args);

/// `everygraph query NAME …`.
#[derive(Debug)]
pub(crate) struct QueryArgs(pub(crate) Args);

/// The subcommands of `verb`, one per name of the registry.
fn augment(cmd: Command, verb: Verb) -> Command {
    let listing = verb.listing();
    cmd.override_help(operations::help(&listing, verb))
        .subcommand_required(true)
        .subcommands(operations::subcommands(&listing, verb))
}

/// What `matches` of `verb` ask.
fn parse(matches: &ArgMatches, verb: Verb) -> Result<Args, clap::Error> {
    let missing = || clap::Error::new(clap::error::ErrorKind::MissingSubcommand);
    let (name, sub) = matches.subcommand().ok_or_else(missing)?;
    Ok(Args {
        asked: operations::asked(&verb.listing(), (verb, name), sub)?,
        graph: sub
            .get_one::<PathBuf>("graph")
            .cloned()
            .ok_or_else(missing)?,
        top: sub.get_one::<usize>("top").copied(),
        by: sub.get_one::<String>("by").cloned(),
        node_type: (sub.try_get_one::<String>("node-type").ok().flatten()).cloned(),
        dry_run: verb == Verb::Explain
            || sub.try_get_one::<bool>("dry-run").ok().flatten() == Some(&true),
        on: match verb {
            Verb::Run | Verb::Explain => Threads::from_arg_matches(sub)?,
            Verb::Query => Threads::default(),
        },
        common: match verb {
            Verb::Run => Common::from_arg_matches(sub)?,
            Verb::Explain => Planned::from_arg_matches(sub)?.into(),
            Verb::Query => Queried::from_arg_matches(sub)?.into(),
        },
    })
}

macro_rules! verb_args {
    ($args:ty, $verb:expr) => {
        impl FromArgMatches for $args {
            fn from_arg_matches(matches: &ArgMatches) -> Result<Self, clap::Error> {
                parse(matches, $verb).map(Self)
            }

            fn update_from_arg_matches(&mut self, matches: &ArgMatches) -> Result<(), clap::Error> {
                *self = Self::from_arg_matches(matches)?;
                Ok(())
            }
        }

        impl clap::Args for $args {
            fn augment_args(cmd: Command) -> Command {
                augment(cmd, $verb)
            }

            fn augment_args_for_update(cmd: Command) -> Command {
                augment(cmd, $verb)
            }
        }
    };
}

verb_args!(RunArgs, Verb::Run);
verb_args!(ExplainArgs, Verb::Explain);
verb_args!(QueryArgs, Verb::Query);

impl Args {
    /// The options shared by the commands that compute.
    pub(crate) fn common_mut(&mut self) -> &mut Common {
        &mut self.common
    }

    /// Whether it asks about nodes: it shows no plan and no progress, and keeps nothing.
    fn is_query(&self) -> bool {
        self.asked.verb == Verb::Query
    }

    /// Whether rows are printed, on a terminal, in a pipe or in a document: with `--out`
    /// alone they all go to the file.
    fn prints(&self) -> bool {
        self.common.json || self.common.out.is_none()
    }

    /// Whether they are printed aligned, for a person at a terminal.
    fn aligned(&self) -> bool {
        self.common.out.is_none() && !self.common.json && crate::render::stdout().terminal
    }

    /// The rows printed are the first of these, of the result that `schema` describes, a row for each
    /// of `nodes`: those of the type that `--node-type` names, else all; `None` where that is not
    /// asked for.
    fn of_type<S: ByteSource>(
        &self,
        schema: &Schema,
        nodes: &Nodes<'_, S>,
    ) -> Result<Option<Range<usize>>, Failure> {
        let Some(name) = &self.node_type else {
            return Ok(None);
        };
        let dictionary = nodes.dictionary();
        let is_by_node =
            schema.domain == Domain::Nodes && !matches!(schema.first, First::Groups(_));
        let named = dictionary.of_type(name).filter(|_| is_by_node);
        named
            .map(|named| {
                let nodes = named.nodes();
                Some(nodes.start as usize..nodes.end as usize)
            })
            .ok_or_else(|| {
                let types: Vec<_> = dictionary.types().collect();
                let rows = is_by_node.then_some(&types[..]);
                let message = message::no_node_type(name, rows);
                Failure::of_class(message).on_existing_file()
            })
    }

    /// What ranks the rows printed of the result `schema` describes: `--by`, else what it
    /// declares, with `--top N` and where a person looks at the nodes, who asks which comes
    /// first; `None` leaves them in the order of the table, which for groups is the largest
    /// first, and for some queries says it all ([`First::Order`]). A column has the name that the
    /// graph gives it, by `names`.
    fn order(&self, schema: &Schema, names: &EdgeNames) -> Result<Option<First>, Failure> {
        let Some(by) = &self.by else {
            let ranks = schema.domain == Domain::Nodes || self.is_query();
            let ranked = self.top.is_some() || self.aligned() && ranks;
            let first = ranked.then_some(schema.first);
            return Ok(first.filter(|first| !matches!(first, First::Order(_))));
        };
        let columns: Vec<_> = (schema.orders())
            .map(|c| (names.name(schema, c), c.name))
            .collect();
        match columns.iter().find(|(name, _)| *name == by) {
            // The groups are ranked when they are made.
            Some(_) if matches!(schema.first, First::Groups(_)) => Ok(Some(schema.first)),
            Some((_, name)) => Ok(Some(First::Highest(name))),
            None => {
                let columns: Vec<&str> = columns.iter().map(|(name, _)| *name).collect();
                let message = message::no_order(self.asked.name, by, &columns);
                Err(Failure::of_class(message).on_existing_file())
            }
        }
    }
}

/// Runs the command; returns the exit status.
pub(crate) fn main(args: &Args) -> u8 {
    let machine = everygraph_host::machine(Some(&args.graph));
    execute(args, &machine).unwrap_or_else(|failure| failure.report(args.common.json))
}

/// The detail of the line of a phase of `op` that made `output`.
fn phase_detail(op: &Call, output: &Table) -> String {
    let dot = crate::render::stderr().dot();
    everygraph_host::text::phase_detail(output.facts(), message::tolerance(op), dot)
}

/// The call of `args` on `machine`: [`main`], with the machine as an argument. A signal
/// stops it from the start (C-7): see [`watch`].
fn execute(args: &Args, machine: &Machine) -> Result<u8, Failure> {
    let at = Watched {
        at: Shared::default(),
        stop: Arc::new(Stop::of(args)),
    };
    let watch =
        watch(&at).map_err(|e| failure::internal(&format!("Cannot handle signals: {e}.")))?;
    let done = call_of(args, machine, &at);
    match (done, watch.end()) {
        // The signal came while the rows were printed: they are cut short.
        (Ok(_), Some(reason)) => Ok(reason.status()),
        (done, _) => done,
    }
}

/// The call of `args` on `machine`, its stage told to `at`.
fn call_of(args: &Args, machine: &Machine, at: &Watched) -> Result<u8, Failure> {
    graph_first(args)?;
    let started = (Instant::now(), everygraph_io::now_ns());
    let ran_on = RanOn::now(&args.graph, None, machine.pages.page);
    let common = &args.common;
    if let Some(out) = &common.out {
        table::format_of(out)?;
        let sets = args.asked.files.iter().map(|(_, file)| file);
        for input in std::iter::once(&args.graph).chain(sets) {
            failure::over_input(input, out)?;
        }
        match args.asked.verb {
            Verb::Run | Verb::Query => failure::can_write(out, common.overwrite)?,
            Verb::Explain => failure::can_create(out)?,
        }
    }
    // The process's ledger: the budget asked for, or the default now, or none where the
    // system reports no memory figure (P-11).
    let cores = args.on.threads.unwrap_or(machine.cores).get();
    let asked = crate::machine::within(common.memory.as_ref(), machine.memory.as_ref(), cores)
        .map_err(Failure::on_existing_file)?;
    let process =
        budget::given_or_default(asked, machine.memory.as_ref(), cores).unwrap_or(budget::NO_LIMIT);
    let budgeted = Budgeted {
        bytes: process,
        from: (common.memory.as_ref()).map_or(Origin::Default, |given| given.origin),
        memory: machine.memory,
    };
    let (on, file) = graph::map(&args.graph)?;
    let opening = opening(args, machine, (&on, &file), &budgeted)?;
    if let Some(refused) = budgeted.refusal(&opening, &args.graph) {
        return Err(refused);
    }
    let root = planner::process_ledger(process, everygraph_io::PAGES)
        .map_err(|e| graph::past_opening(budgeted.limits(), e))?;
    let limits = budgeted.limits();
    let asked = budgeted.asked();
    planned(args, machine, (on, file), (&root, limits), asked, |call| {
        carry_out(call, args, (limits, at), (started, &ran_on))
    })
}

/// What opening the graph file of `args`, held open as `on` and mapped as `file`, takes for its
/// call: with what the run needs on `machine`, as the file tells it, where `budgeted` does not hold
/// the opening.
fn opening(
    args: &Args,
    machine: &Machine,
    (on, file): (&File, &Container<MmapSource>),
    budgeted: &Budgeted,
) -> Result<Fixed, Failure> {
    // A record that cannot be read is told when the graph is opened.
    let recorded = Recorded::of(file).unwrap_or_default();
    let nodes = recorded.nodes.unwrap_or(u32::MAX);
    // Each is read beside those before it.
    let sets = (args.asked.files.iter()).fold((0, 0), |(most, kept), (_, set)| {
        let (reading, list) = node_set::bytes(set, nodes, args.asked.nodes_are());
        (most.max(kept + reading), kept + list)
    });
    // What a call reads does not follow which nodes it names, but for a query: the index says
    // what that reads, once the graph is open.
    // It does follow whether it has a set, whose list `sets` counts.
    let lists = args.asked.files.iter();
    let lists = lists.map(|(name, _)| (*name, NodeList::counted(0)));
    let op = (!args.is_query())
        .then(|| {
            let weight = recorded.weight.as_deref();
            call(&args.asked, lists.collect(), weight, |_| Ok(0))
        })
        .transpose()?;
    let needs = op.as_ref().and_then(|op| op.needs(recorded.directed).ok());
    let opens = Opens {
        calls: true,
        identifiers: true,
        sets,
        events: needs.is_some_and(|needs| needs.counts_edges()),
    };
    let opening = opens.planned(file, args.asked.name, false);
    let ahead = match &op {
        Some(op) if opening.smallest() > budgeted.bytes => {
            refused_ahead(args, machine, (on, file), budgeted, (op, &recorded, opens))?
        }
        _ => None,
    };
    Ok(Fixed {
        before: Some(Before::Opening(ahead.map(Box::new))),
        ..opening
    })
}

/// The refusal of the call `op` of `args` in what `budgeted` gives, as the file of its graph tells
/// it before the graph is open: it is `recorded` there, and the call `opens` it.
///
/// # Errors
///
/// What no budget runs.
fn refused_ahead(
    args: &Args,
    machine: &Machine,
    (on, file): (&File, &Container<MmapSource>),
    budgeted: &Budgeted,
    (op, recorded, opens): (&Call, &Recorded, Opens),
) -> Result<Option<Refusal>, Failure> {
    let facts = everygraph_host::facts_ahead(file, &args.graph, (recorded, &opens.opening(file)));
    let Some((ids, facts)) = IdForm::about(file).zip(facts) else {
        return Ok(None);
    };
    let size = (facts.nodes, facts.edges, facts.shape());
    let names = EdgeNames::default();
    let (request, ..) = request(args, op, (&ids, &names), size, budgeted.asked())?;
    // The ledger of the process has no more than its budget.
    let request = Request {
        room: Some(budgeted.bytes),
        ..request
    };
    let on = (args.graph.as_path(), on);
    match everygraph_host::refused_ahead(file, facts, on, (op, &request), machine) {
        Some(run) if run.cause != Cause::Budget => Err(refused(&run, op, &args.graph)),
        run => Ok(run.map(|run| ids.ahead(run))),
    }
}

/// What the call `op` of `args` is planned with in the budget `asked`, on a graph of so many
/// `nodes` and `edges` and of this `shape`, whose identifiers have the form `ids` and whose edges
/// have these `names`: with the rows that
/// it holds once the run is done, and the bytes of its `--out` on the disk of the graph's file. Then
/// the most bytes that the file of `--out` takes, and what ranks the rows printed.
///
/// # Errors
///
/// `--by` names no column that ranks the rows.
fn request(
    args: &Args,
    op: &Call,
    (ids, names): (&IdForm, &EdgeNames),
    (nodes, edges, shape): (u32, u64, Shape),
    asked: Option<(u64, Origin)>,
) -> Result<(Request, Option<u64>, Option<First>), Failure> {
    // What the rows hold while they are printed or written, once the run is done: the
    // plan counts it in a stage after the run. `--out` writes every row, a batch at a
    // time; else a batch holds the rows shown.
    let rows = if args.is_query() {
        most_rows(op, edges)
    } else {
        nodes as usize
    };
    let to = args.common.out.as_deref();
    let batch = if to.is_some() {
        rows
    } else {
        shown_rows(args, rows)
    };
    let order = args.order(&op.result(shape), names)?;
    let shown = (batch, args.prints(), order.is_some(), args.aligned());
    // An output on the disk of the graph's file goes before the result kept there (P-5).
    let size = (u64::from(nodes), edges, shape);
    // How many rows a query has is known at its end.
    let out = (to.filter(|_| !args.is_query())).map(|out| table::file_bytes(out, ids, op, size));
    let shared = to.is_some_and(|out| everygraph_io::same_disk(&args.graph, directory(out)));
    let request = Request {
        memory: asked,
        threads: args.on.threads.map(|t| (t, Origin::Argument)),
        after: table::rows_bytes(ids, op, (rows, shape), shown, to),
        output: out.filter(|_| shared).unwrap_or(0),
        keep: args.asked.keep,
        ..Request::default()
    };
    Ok((request, out, order))
}

/// The most rows that the answer of the query `op` has, on a graph of `edges` edges.
fn most_rows(op: &Call, edges: u64) -> usize {
    let limit = match op.args().value(LIMIT) {
        _ if op.args().shown().is_some() => op.args().shown().map(|shown| shown.rows as u64),
        Some(&Arg::Int(limit)) => Some(limit.unsigned_abs()),
        _ => None,
    };
    let given = op.args().given().count() as u64;
    // Each edge joins two nodes, and a node without one can have a row.
    let most = limit.unwrap_or(1).saturating_mul(given);
    usize::try_from(most.min(2 * edges + given)).unwrap_or(usize::MAX)
}

/// The query `op` as `args` shows it: the rows that are ranked for a person are the first of all
/// that there are, unless `--limit` says to stop before. Those of the queries whose order says it
/// all are its first ones ([`First::Order`]), as many as `--top` asks for.
fn ranking(args: &Args, op: Call, order: Option<First>, shape: Shape) -> Result<Call, Failure> {
    let Some(most) = default_limit(&args.asked, &op) else {
        return Ok(op);
    };
    let with = |limit| {
        op.with(LIMIT, Arg::Int(limit))
            .map_err(|e| failure::internal(&format!("{e:?}")))
    };
    let of_all = matches!(op.result(shape).first, First::Highest(_) | First::Lowest(_));
    if let Some(by) = order.filter(|_| of_all && args.common.out.is_none()) {
        // A pipe gets as many as without a ranking.
        let rows = args.top.unwrap_or_else(|| shown_rows(args, most));
        return Ok(with(i64::MAX)?.showing(operation::Shown { by, rows }));
    }
    match args.top.filter(|&top| top > most && args.prints()) {
        Some(top) => with(i64::try_from(top).unwrap_or(i64::MAX)),
        None => Ok(op),
    }
}

/// The rows that a call as `asked` stops at, where that is for its operation to say: `None` where
/// `--limit` says it, or nothing does.
fn default_limit(asked: &ParsedCall, op: &Call) -> Option<usize> {
    let given = asked.given.iter().any(|(name, _)| *name == LIMIT);
    let limit = op
        .entry()
        .params
        .iter()
        .find(|p| p.name == LIMIT && !given)?;
    match limit.default {
        Some(Literal::Int(limit)) => usize::try_from(limit).ok(),
        _ => None,
    }
}

/// How the answer `table` of a query is cut short: by its limit or its time, or in a pipe by the
/// default limit after the ranking by `order`.
fn cut(args: &Args, table: &Table, order: Option<First>) -> Option<Truncated> {
    let ranked = || {
        let (rows, total) = (table.rows() as u64, table.ranked?);
        let piped = !args.aligned() && !args.common.json && args.top.is_none();
        (order.is_some() && piped && total > rows).then_some(Truncated {
            by: Cut::Limit,
            limit: rows,
            rows,
            reached: None,
            total: Some(total),
        })
    };
    table.truncated.or_else(ranked)
}

/// A node typed before the graph: when the graph named is not a file and the node is,
/// a usage error says the order, with the command to type.
fn graph_first(args: &Args) -> Result<(), Failure> {
    let Some((_, node)) = args.asked.nodes.first() else {
        return Ok(());
    };
    if args.graph.is_file() || !Path::new(node).is_file() {
        return Ok(());
    }
    let graph = args.graph.to_string_lossy();
    let mut words = stop::arguments();
    // The two words as typed: side by side, else the graph's first and the node after.
    let at = words
        .windows(2)
        .position(|w| w[0] == graph && w[1] == *node)
        .map(|i| (i, i + 1))
        .or_else(|| {
            let i = words.iter().position(|w| *w == graph)?;
            let j = words[i + 1..].iter().position(|w| w == node)?;
            Some((i, i + 1 + j))
        });
    if let Some((i, j)) = at {
        words.swap(i, j);
    }
    let what = format!(
        "{} {} takes the GRAPH first, then the NODE.",
        args.asked.verb.word(),
        dashed(args.asked.name)
    );
    Err(Failure::new("UsageError", what, failure::USAGE)
        .ways(vec![(stop::command(&words), String::new())])
        .on_existing_file())
}

/// A call that is planned: its graph, open in the process's ledger, and its plan.
struct Opened<'a, 'g> {
    root: &'a Arc<Budget>,
    /// The accountant of the budget the graph is open in.
    memory: &'a Memory,
    file: &'a GraphFile<MmapSource>,
    nodes: &'a Nodes<'g, Section<'g, MmapSource>>,
    op: &'a Call,
    /// What ranks the rows printed.
    order: Option<First>,
    /// The nodes of the type asked for ([`Args::of_type`]).
    of_type: Option<Range<usize>>,
    parts: &'a DataParts<'g, MmapSource>,
    plan: Plan,
    /// The most bytes that the file of `--out` takes.
    out: Option<u64>,
    /// What the graph calls the weight of its edges, and the type of their times.
    names: &'a EdgeNames,
    /// Which of the nodes that a query is given are not in the graph.
    unknown: Unknown,
    session: run::Session,
    /// From before the graph was opened: what the plan counts of the open graph is
    /// measured too.
    untracked: untracked::Measure,
    clock: CallClock,
}

/// Opens the graph of `args`, its file held open and mapped, in `root`, the process's ledger,
/// within `limits`, which hold its opening; plans its call on `machine` with the budget
/// `asked`, and gives both to `then`.
fn planned<T>(
    args: &Args,
    machine: &Machine,
    mapped: (File, Container<MmapSource>),
    (root, limits): (&Arc<Budget>, Limits),
    asked: Option<(u64, Origin)>,
    then: impl FnOnce(Opened<'_, '_>) -> Result<T, Failure>,
) -> Result<T, Failure> {
    // The root holds the reserve itself: the process's part from the start, and each
    // call's part in its claim (`Plan::claim`), so the monitor adds none.
    let _monitor = everygraph_io::Monitor::start(Arc::clone(root), 0, true);
    let budget = Arc::new(
        Budget::within(root, root.limit(), 0)
            .expect("a budget that claims nothing is never refused"),
    );
    let memory = Memory::from(Arc::clone(&budget));
    let untracked = untracked::Measure::start();
    let file = graph::for_call(&args.graph, mapped, &memory, limits)?;
    let nodes = Nodes::new(graph::dictionary(
        file.graph(),
        &args.graph,
        &memory,
        limits,
    )?);
    let (mut sets, mut unknown) = (Vec::new(), Unknown::default());
    for (name, set) in &args.asked.files {
        let form = (args.asked.nodes_are(), &mut unknown);
        let set = node_set::read(set, &nodes, &args.graph, (&memory, limits), form)?;
        sets.push((*name, set));
    }
    if let Some((name, given)) = args.asked.several() {
        let mut ids = Vec::with_capacity(given.len());
        for text in given {
            let id = find(&nodes, text, args, limits)?;
            ids.push(unknown.count(id, || text.to_owned()));
        }
        let set = NodeList::new(ids, &memory);
        sets.push((name, set.map_err(|e| graph::past_opening(limits, e))?));
    }
    let op = call(&args.asked, sets, file.graph().weight(), |text| {
        lookup(&nodes, text, args, limits)
    })?;
    let graph = file.graph();
    let size = (graph.nodes(), graph.edges(), file.shape());
    let of_type = args.of_type(&op.result(file.shape()), &nodes)?;
    let names = file.edge_names();
    // A query reads the identifiers that it shows, and no other.
    let ids = (args.is_query().then(|| IdForm::about(graph.container()))).flatten();
    let ids = ids.map_or_else(|| nodes.form(), Ok);
    let ids = ids.map_err(|e| graph::unread(&args.graph, limits, e))?;
    let op = if args.is_query() {
        let order = args.order(&op.result(file.shape()), &names)?;
        ranking(args, op, order, file.shape())?
    } else {
        op
    };
    let (request, out, order) = request(args, &op, (&ids, &names), size, asked)?;
    let session = run::Session::new();
    let clock = CallClock::start();
    let parts = DataParts::of(&file, None, &op).and_then(|mut parts| {
        parts.open(&memory)?;
        Ok(parts.one_call(&budget))
    });
    let parts = parts.map_err(|e| graph::open_error(&args.graph, e, limits))?;
    let own = budget.used() + session.ledger_bytes();
    let plan = parts
        .plan(&op, &session, request, (root, own), machine)
        .map_err(|e| match e {
            PlanError::Run(e) => kernel_failure(e, &op, &args.graph, limits),
            PlanError::Refused(r) => refused(&r, &op, &args.graph),
        })?;
    then(Opened {
        root,
        memory: &memory,
        file: &file,
        nodes: &nodes,
        op: &op,
        order,
        of_type,
        parts: &parts,
        plan,
        out,
        names: &names,
        unknown,
        session,
        untracked,
        clock,
    })
}

/// Carries out `call`, the call of `args`, started at `started`: its plan alone with
/// `--dry-run`; else the run, admitted with all its memory before any work, then its
/// rows, once the grant of the run is given back.
#[expect(
    clippy::too_many_lines,
    reason = "one call, from its admission to its output, in the order it happens"
)]
fn carry_out(
    call: Opened<'_, '_>,
    args: &Args,
    (limits, at): (Limits, &Watched),
    ((started, started_at), ran_on): ((Instant, Option<i64>), &RanOn),
) -> Result<u8, Failure> {
    let Opened {
        root,
        memory,
        file,
        nodes,
        op,
        order,
        of_type,
        parts,
        plan,
        out: out_bytes,
        names: edges,
        unknown,
        mut session,
        untracked,
        clock,
    } = call;
    let common = &args.common;
    let corrupt = |e: DictionaryError| graph::unread(&args.graph, limits, e);
    let names = Names::of(nodes.dictionary());
    lock(&at.at).names = names.clone();
    let no_room =
        (common.out.as_deref().zip(out_bytes)).and_then(|(out, needs)| no_room(op, out, needs));
    if args.dry_run {
        return dry_run(&plan, args, &names, no_room);
    }
    // The refusal is that of the refused plan, also when another call took memory since
    // the plan was made.
    let grant = plan.admit(root, &mut session).map_err(|p| {
        refused(
            p.refusal().expect("a plan that was not admitted"),
            op,
            &args.graph,
        )
    })?;
    if let Some(no_room) = no_room {
        return Err(no_room);
    }
    let plan = grant.plan();
    let style = crate::render::stderr();
    let document = everygraph_host::document::plan(plan);
    for warning in message::of_plan(&document) {
        failure::warning(&warning);
    }
    // A long operation prints its plan block, and then its phase line (P-3).
    let long = !args.is_query() && everygraph_host::render::long(&document);
    if long {
        progress::print(
            style,
            Event::Plan {
                document: &document,
                long,
            },
        );
    }
    let name = op.name();
    let cached = plan.kept();
    let lines = Lines::new(style.progress(common.plain()), long);
    lock(&at.at).now = Some(Arc::clone(lines.now()));
    // The watch of a call ends the process ([`watch`]): this one counts.
    let read = Arc::default();
    let reads_again = |plan: &planner::Plan| {
        if let Some(again) = plan.read_again() {
            lines.reads_again(again.edges);
        }
    };
    reads_again(plan);
    let at_counts = AtCounts::of(plan);
    let follow = Follow {
        stop: None,
        begin: &|p, pass| lines.start(Phase::read(p.name, p.passes, pass, &read)),
        counted: &|was, now| {
            for warning in at_counts.say(was, now) {
                if warning.code == "read-again" {
                    reads_again(now);
                }
                failure::warning(&warning);
            }
        },
        clock: Some(&clock),
        watch: &read,
    };
    let (lists, held) = (parts.lists(), grant.memory());
    let mut output = run::execute_then(plan, &lists, &held, &mut session, &follow, Ok)
        .map_err(|e| kernel_failure(e, op, &args.graph, (plan.budget(), limits.1)))?;
    let mut stored_in = None;
    if cached {
        lines.kept(name, &phase_detail(op, &output));
        stored_in = Some(args.graph.display().to_string());
    } else {
        output.run.measured(&grant.budget().report(), &untracked);
        lines.done(name, &phase_detail(op, &output));
        if plan.stored() {
            // A signal waits until the result is whole in the file, or not in it.
            lock(&at.at).stage = Stage::Keep;
            match everygraph_host::keep(file, op, &output, started_at, &grant.memory()) {
                Ok(()) => stored_in = Some(args.graph.display().to_string()),
                Err(why) => {
                    let file = args.graph.display().to_string();
                    failure::warning(&message::unkept(Surface::Command, &file, why));
                }
            }
        }
    }
    // A signal that came while the result was kept stops the call here, before any
    // output: the stop block says the result is kept.
    let kept = stored_in.is_some();
    if let Some(reason) = at.advance(Stage::Output {
        kept,
        written: false,
    }) {
        return Ok(reason.status());
    }
    // The rows are held once the run has given back its grant: the plan counts them in
    // the stage after the run.
    drop(grant);
    if args.is_query() {
        let shown = (output.columns()).filter_map(|(_, column, valid)| match column {
            Column::Node(ids) => Some((ids, valid)),
            _ => None,
        });
        let shown = shown.flat_map(|(ids, valid)| {
            let has = move |&i: &usize| is_valid(valid, i);
            (0..ids.len()).filter(has).map(|i| ids[i])
        });
        nodes.form_of(shown).map_err(corrupt)?;
    }
    let cut = cut(args, &output, order);
    // What a person sees of a result of groups is a row for each group.
    let groups = match args.prints() {
        true => output
            .groups(memory)
            .map_err(|e| kernel_failure(e.into(), op, &args.graph, limits))?,
        false => None,
    };
    let shown = (args.prints())
        .then(|| {
            let table = groups.as_ref().unwrap_or(&output);
            let among = of_type.unwrap_or(0..table.rows());
            shown((table, edges), args, (order, among), (memory, limits))
        })
        .transpose()?;
    if let Some(out) = &common.out {
        let rows_written = output.rows() as u64;
        lines.start(Phase::told("writing", "rows", Some(rows_written)));
        let truncated = cut.map(|cut| message::truncated(op, &cut));
        let meta = everygraph_host::table::meta(op.name(), truncated);
        let table = (&output, edges, &*meta);
        let written = table::write_result(out, nodes, (memory, limits), table, &lines, &corrupt);
        let bytes = written.map_err(|failure| match kept {
            true => failure.kept_in(&args.graph, !cached),
            false => failure,
        })?;
        if let Some(reason) = at.advance(Stage::Output {
            kept,
            written: true,
        }) {
            return Ok(reason.status());
        }
        stored_in = Some(out.display().to_string());
        let rows = counted(rows_written, "row", "rows");
        lines.done("writing", &rows);
        if !common.json {
            let made = MadeReport {
                facts: vec![size(bytes), rows],
                seconds: started.elapsed().as_secs_f64(),
                kept_in: kept.then(|| progress::file_name(&args.graph)),
                ..MadeReport::default()
            };
            progress::made(out, made);
        }
    }
    if let Some(reason) = at.advance(Stage::Print) {
        return Ok(reason.status());
    }
    let stdout = crate::render::stdout();
    // What is left when the rows cannot be printed.
    let unprinted = |failure: Failure| match &common.out {
        Some(out) => failure.written(out),
        None if kept => failure.kept_in(&args.graph, !cached),
        None => failure,
    };
    if let (Some(shown), true) = (&shown, common.json) {
        let done = Done {
            op,
            asked: &args.asked,
            output: &output,
            shown,
            stored_in,
            cached,
            directed: file.graph().directed(),
            ran_on,
            cut,
            unknown: args.asked.asks_many().then_some(unknown.unknown),
        };
        let mut out = io::BufWriter::new(io::stdout().lock());
        done.write(args, nodes, memory, &mut out, &corrupt)
            .map_err(unprinted)?;
    } else if let Some(shown) = &shown {
        if output.schema().domain == Domain::One {
            // An answer that is one value is that value alone, on a terminal and in a pipe.
            shown.value(&mut io::stdout().lock()).map_err(unprinted)?;
        } else if stdout.terminal {
            let facts = facts_text(&output, stdout);
            let head = if facts.is_empty() {
                String::new()
            } else {
                format!("{facts}\n\n")
            };
            let mut out = io::BufWriter::new(io::stdout().lock());
            let hidden = shown
                .aligned(nodes, memory, (stdout, &head), &mut out, &corrupt)
                .map_err(unprinted)?;
            if args.is_query() {
                query_footer(file, op, shown, &hidden);
            } else {
                let kept = stored_in.is_some().then_some(cached);
                footer(args, op, shown, &hidden, kept);
            }
        } else {
            let mut out = io::BufWriter::new(io::stdout().lock());
            shown
                .piped(nodes, memory, &mut out, &corrupt)
                .map_err(unprinted)?;
        }
    }
    if let Some(short) = message::not_converged(Surface::Command, op, output.facts()) {
        failure::warning(&Warning {
            message: short.headline,
            why: short.why.join("\n"),
            ways: short.ways,
            ..Warning::default()
        });
    }
    if unknown.unknown > 0 {
        let of = (unknown.unknown, unknown.given);
        let graph = args.graph.display().to_string();
        failure::warning(&message::unknown_nodes(&unknown.first, &graph, of));
    }
    if let Some(cut) = &cut {
        let column = |by: First| {
            let schema = output.schema();
            let spec = schema.columns.iter().find(|spec| spec.name == by.column());
            spec.map_or(by.column(), |spec| edges.name(schema, spec))
        };
        let kept = match order.filter(|_| args.prints()).map(column) {
            None => Kept::First,
            Some(column) if output.truncated.is_some() => Kept::RankedAfter(column),
            Some(column) => Kept::Highest(column),
        };
        failure::warning(&message::cut_short(Surface::Command, op, cut, kept));
    }
    if !common.json && !args.is_query() {
        memory_note(file, root);
    }
    Ok(0)
}

/// The refusal of the output `out` of `op`, which takes up to `needs` bytes, when its disk
/// has no room for it (P-5).
fn no_room(op: &Call, out: &Path, needs: u64) -> Option<Failure> {
    let free = everygraph_io::storage(directory(out))?.free_bytes?;
    (free < needs).then(|| {
        let path = out.display().to_string();
        Failure::of(
            message::no_room(op.name(), &path, needs, free),
            failure::NO_MEMORY,
        )
    })
}

/// The dim line under the result of a process that peaked above the budget of `root`,
/// as its system counts it, the rest being pages of `file`. The run is the process: what
/// it held is the peak of `root`, with the reserve that the budget holds (P-21).
fn memory_note(file: &GraphFile<MmapSource>, root: &Budget) {
    let name = file
        .path()
        .and_then(Path::file_name)
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    let note = everygraph_io::process_peak().and_then(|peak| {
        let held = (root.peak(), root.limit());
        message::memory_note(peak, || file.resident(), held, &name)
    });
    if let Some(note) = note {
        let style = crate::render::stderr();
        let text = crate::render::wrap("", 0, &note, crate::render::WIDTH);
        let _ = writeln!(io::stderr(), "{}", style.dim(&text));
    }
}

/// Where a call of `run` or `explain` is, for what a signal stops (§ 5.4).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Stage {
    /// Until the result is kept: the graph file is as it was.
    #[default]
    Run,
    /// The result is being kept in the graph file.
    Keep,
    /// The result is `kept` in the graph file, or is not to be; it is to be printed, or
    /// written to `--out`, which is `written` once whole.
    Output { kept: bool, written: bool },
    /// The result is being printed: a stop cuts it short.
    Print,
}

/// What the watch of a call knows of it: its stage, how the graph's nodes are named, once the
/// graph is open, its phases, and whether its stop block was printed.
#[derive(Debug, Default)]
struct At {
    stage: Stage,
    names: Names,
    /// Its phases, once it runs.
    now: Option<SharedNow>,
    stopped: bool,
}

type Shared = Arc<Mutex<At>>;

fn lock(at: &Shared) -> std::sync::MutexGuard<'_, At> {
    at.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A call as its watch and the call itself see it: where it is, and how it stops.
struct Watched {
    at: Shared,
    stop: Arc<Stop>,
}

impl Watched {
    /// The call goes on to `next`, unless a signal came: then the stop block of the
    /// stage it came in is printed (once, by the call or by its watch), and its reason
    /// is returned. The stage `Output` is entered before the check, so that a signal
    /// that waited for the result to be kept says that it is; `Print` after it, so that
    /// a signal before any row is printed has its block.
    fn advance(&self, next: Stage) -> Option<stop::Reason> {
        let mut at = lock(&self.at);
        if next != Stage::Print {
            at.stage = next;
        }
        let Some(reason) = stop::requested() else {
            at.stage = next;
            return None;
        };
        if !at.stopped {
            at.stopped = true;
            self.stop.block(&at, reason);
        }
        Some(reason)
    }
}

/// What the stop block of a call of `args` says (§ 5.4).
struct Stop {
    name: &'static str,
    graph: PathBuf,
    out: Option<PathBuf>,
    asked: ParsedCall,
    memory: Option<String>,
    command: String,
    job: String,
    json: bool,
}

impl Stop {
    fn of(args: &Args) -> Self {
        let command = stop::typed();
        let canonical = native::canonical(&args.graph).display().to_string();
        let memory = args.common.memory.as_ref();
        Self {
            name: args.asked.name,
            graph: args.graph.clone(),
            out: args.common.out.clone(),
            asked: args.asked.clone(),
            // A budget from the environment is the environment's in Python too.
            memory: memory
                .filter(|m| m.origin == Origin::Argument)
                .map(|m| m.text.clone()),
            job: native::job_id(&[args.asked.verb.word(), &canonical, &command]),
            command,
            json: args.common.json,
        }
    }

    /// Prints the stop block of a call that `at` describes, stopped for `reason`, and
    /// with `--json` the stop document.
    fn block(&self, at: &At, reason: stop::Reason) {
        let name = self.name;
        let file = |p: &Path| {
            p.file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
        };
        let graph = file(&self.graph);
        let (during, kept, written) = match at.stage {
            Stage::Output { kept, written } => ("writing", kept, written),
            _ => (name, false, false),
        };
        // The phase that runs: also the build of what the calculation reads.
        let running = at.now.as_ref().and_then(progress::running);
        let (during, fraction) = running.unwrap_or((during, None));
        let partial = (self.out.as_ref())
            .map(|o| everygraph_io::partial(o))
            .filter(|p| p.exists())
            .map(|p| everygraph_host::build::shown(&p));
        let mut made = Vec::new();
        let mut words = Vec::new();
        if kept {
            made.push(everygraph_host::build::shown(&self.graph));
            words.push(format!("{name} kept in {graph}"));
        }
        match &self.out {
            Some(out) if written => {
                made.push(everygraph_host::build::shown(out));
                words.push(format!("{} written", file(out)));
            }
            Some(out) if kept => words.push(format!("no {} yet", file(out))),
            Some(out) => words.push(format!("nothing: there is no {} yet", file(out))),
            None if !kept => words.push(format!("nothing: {graph} is unchanged")),
            None => {}
        }
        let stopped = json!({
            "reason": reason.name(),
            "during": during,
            "fraction": fraction,
            "kept": if kept { vec![name] } else { Vec::new() },
            "dropped": [during],
            "scratch": null,
            "partial": partial,
            "written": made,
            "resume": {"python": self.python(&at.names), "command": self.command},
            "discard": partial.iter().collect::<Vec<_>>(),
        });
        let style = crate::render::stderr();
        stop::report(
            &stopped,
            &words.join("; "),
            (name, &self.job),
            self.json,
            style,
        );
    }

    /// The call in Python: [`python_call`], with the budget given.
    fn python(&self, names: &Names) -> String {
        let call = python_call(&self.asked, names);
        match &self.memory {
            Some(memory) => {
                let given = if call.ends_with("()") { "" } else { ", " };
                format!(
                    "{}{given}memory={})",
                    &call[..call.len() - 1],
                    json!(memory)
                )
            }
            None => call,
        }
    }
}

/// Watches for a signal while the call `at` runs, from its start: on one, prints the
/// stop block of § 5.4 (and with `--json` the stop document) and ends the process with
/// its status. Until the result is kept the graph file is as it was; while it is kept
/// the signal waits, and the call stops once it is kept ([`Watched::advance`]); a stop
/// while `--out` is written leaves only `FILE.partial`; one while the rows are printed
/// cuts them short, with no block.
fn watch(at: &Watched) -> io::Result<stop::Watch> {
    let (at, stop) = (Arc::clone(&at.at), Arc::clone(&at.stop));
    stop::Watch::start(move |reason| {
        let mut at = lock(&at);
        match at.stage {
            Stage::Keep => return stop::Act::Wait,
            Stage::Print => return stop::Act::End,
            Stage::Run | Stage::Output { .. } => {}
        }
        if !at.stopped {
            at.stopped = true;
            stop.block(&at, reason);
        }
        stop::Act::End
    })
}

/// The Python call that `asked` makes, as the stop block's `resume` writes it (§ 5.4):
/// its nodes, as `names` says of the graph (as typed, text, before the graph is open), then
/// each option given, by name, after the import that one needs.
fn python_call(asked: &ParsedCall, names: &Names) -> String {
    let nodes = asked.nodes.iter();
    let mut given: Vec<String> = nodes.map(|(_, text)| names.python(text)).collect();
    if asked.several().is_some() {
        given = vec![format!("[{}]", given.join(", "))];
    }
    for (name, value) in &asked.given {
        let value = match value {
            Arg::Real(x) => format!("{x:?}"),
            Arg::Count(x) => x.to_string(),
            Arg::Int(x) => x.to_string(),
            Arg::Bool(b) => (if *b { "True" } else { "False" }).to_owned(),
            Arg::Choice(c) => json!(c).to_string(),
            Arg::Text(t) => json!(t).to_string(),
            _ => continue,
        };
        given.push(format!("{name}={value}"));
    }
    let mut import = String::new();
    for (name, file) in &asked.files {
        let (nodes, module) = node_set::python(file, names);
        given.push(format!("{name}={nodes}"));
        import = module.map_or(import, |module| format!("import {module}; "));
    }
    match &asked.weight {
        Some((_, Weight::Pairs)) => given.push("weight=False".to_owned()),
        Some((_, Weight::Column(column))) => given.push(format!("weight={}", json!(column))),
        Some((_, Weight::Default)) | None => {}
    }
    match asked.keep {
        Keep::Keep => {}
        Keep::Apart => given.push("keep=False".to_owned()),
        Keep::Again => given.push("recompute=True".to_owned()),
    }
    format!("{import}g.{}({})", asked.name, given.join(", "))
}

/// The words of the command that makes the call `asked` on `graph`.
fn words(asked: &ParsedCall, graph: &Path) -> Vec<String> {
    let mut words = vec![
        asked.verb.word().to_owned(),
        dashed(asked.name),
        graph.display().to_string(),
    ];
    words.extend(asked.nodes.iter().map(|(_, text)| text.clone()));
    words.extend(operations::options(asked));
    words
}

/// The command that writes every row of the result of `asked` on `graph`, where what is printed is
/// the first ones: with a `limit`, where the one of the operation is below them.
fn whole_command(asked: &ParsedCall, graph: &Path, limit: Option<u64>) -> String {
    let mut words = words(asked, graph);
    if let Some(limit) = limit {
        words.extend([format!("--{LIMIT}"), limit.to_string()]);
    }
    words.extend(["--out".to_owned(), format!("{}.parquet", asked.name)]);
    stop::command(&words)
}

/// The call `asked` names, on a graph that declares `weight` as its weight column (§ 2.4),
/// with its nodes resolved by `node` and those of its files, `sets`.
fn call(
    asked: &ParsedCall,
    sets: Vec<(&'static str, NodeList)>,
    declared: Option<&str>,
    node: impl Fn(&str) -> Result<u32, Failure>,
) -> Result<Call, Failure> {
    let mut given = asked.given.clone();
    let each = asked.nodes.iter().filter(|_| asked.several().is_none());
    for (name, text) in each {
        given.push((*name, Arg::Node(node(text)?)));
    }
    let command = format!("{} {}", asked.verb.word(), dashed(asked.name));
    given.extend((sets.into_iter()).map(|(name, set)| (name, Arg::Nodes(set))));
    if let Some((p, weight)) = &asked.weight {
        let value = match weight {
            Weight::Column(name) => Arg::Text(name.clone()),
            Weight::Default => p.weight_of(declared),
            Weight::Pairs => Arg::Choice("pairs"),
        };
        given.push((p.name, value));
    }
    everygraph_engine::call(asked.name, given).map_err(|e| match e {
        CallError::Args(ArgError::Range { name, value, range }) => {
            let value = match value {
                Arg::Real(x) => x.to_string(),
                Arg::Count(x) => x.to_string(),
                Arg::Int(x) => x.to_string(),
                other => format!("{other:?}"),
            };
            let option = name.replace('_', "-");
            failure::usage(
                format!("--{option} must be {range}, not {value}."),
                &command,
            )
        }
        CallError::Flags(a, b) => failure::usage(
            format!(
                "--{} cannot be used with --{}.",
                a.replace('_', "-"),
                b.replace('_', "-")
            ),
            &command,
        ),
        e => failure::usage(
            format!(
                "{} cannot take these options ({}).",
                asked.name,
                message::call_error(&e)
            ),
            asked.verb.word(),
        ),
    })
}

/// The command as it was typed for `asked`, with `named` for the node `text`: not where an option
/// has that value, as `--top 1` has, nor the graph file, the first word that no option has.
fn with_node(asked: &ParsedCall, text: &str, named: &str) -> String {
    let mut words = stop::arguments();
    let mut flags = operations::options(asked);
    flags.extend(["--", "--json", "--dry-run", "--overwrite"].map(str::to_owned));
    let mut is_graph = true;
    // After the verb and the name of the operation.
    for at in 2..words.len() {
        let before = &words[at - 1];
        let is_value = before.starts_with('-') && !before.contains('=') && !flags.contains(before);
        if is_value {
            continue;
        }
        if is_graph && !words[at].starts_with('-') {
            is_graph = false;
        } else if words[at] == text {
            named.clone_into(&mut words[at]);
        }
    }
    stop::command(&words)
}

/// The node that `text` names in the graph of the call of `args`, read within `limits`.
fn lookup<S: ByteSource>(
    nodes: &Nodes<'_, S>,
    text: &str,
    args: &Args,
    limits: Limits,
) -> Result<u32, Failure> {
    find(nodes, text, args, limits)?.ok_or_else(|| {
        let graph = args.graph.display().to_string();
        let failure = Failure::of_class(message::unknown_node(text, &graph, None));
        failure.about(&args.graph).on_existing_file()
    })
}

/// The same, `None` where the graph has no such node.
fn find<S: ByteSource>(
    nodes: &Nodes<'_, S>,
    text: &str,
    args: &Args,
    limits: Limits,
) -> Result<Option<u32>, Failure> {
    let graph = args.graph.display().to_string();
    let found = nodes.dictionary().find_text(text.as_bytes());
    let failure = match found.map_err(|e| graph::unread(&args.graph, limits, e))? {
        Found::Node(id) => return Ok(Some(id.get())),
        Found::Unknown => return Ok(None),
        Found::Several(types) => {
            let names = Names::of(nodes.dictionary());
            let ways = types.iter().map(|of_type| {
                let mut asked = args.asked.clone();
                for (_, node) in asked.nodes.iter_mut().filter(|(_, node)| node == text) {
                    *node = format!("{of_type}:{text}");
                }
                let command = with_node(&args.asked, text, &format!("{of_type}:{text}"));
                Way::new(&command, &python_call(&asked, &names), "")
            });
            let several = message::several_nodes(text, &types, &graph, ways.collect());
            Failure::of_class(several)
        }
    };
    Err(failure.about(&args.graph).on_existing_file())
}

/// Prints the plan and what would happen, writes nothing, and returns the exit status
/// (`docs/ux-contract.md` § 2.1: all of it on standard output; with `--json` the plan
/// document alone, S-2). A plan that does not fit is followed by its refusal, which is
/// `no_room` where its output does not fit its disk. A node is shown as `names` says of the
/// graph.
fn dry_run(
    plan: &Plan,
    args: &Args,
    names: &Names,
    no_room: Option<Failure>,
) -> Result<u8, Failure> {
    let mut document = everygraph_host::document::plan(plan);
    let typed = (args.asked.nodes.iter()).map(|(name, text)| (*name, names.document(text)));
    let sets = args
        .asked
        .files
        .iter()
        .map(|(name, _)| (*name, json!(true)));
    everygraph_host::document::typed(&mut document, typed.chain(sets));
    let refusal = plan.refusal().map(|r| refused(r, plan.call(), &args.graph));
    let refusal = refusal.or(no_room.inspect(|failure| {
        document["fits"] = false.into();
        document["refusal"] = failure.document();
    }));
    if args.common.json {
        output::document(&document)?;
    } else {
        let hint = match args.asked.verb {
            Verb::Run | Verb::Query => "the same command without --dry-run",
            Verb::Explain => "the same command with run in place of explain",
        };
        let style = crate::render::stdout();
        // The figures of the stages are aligned with the symbols the stream shows.
        let shown = explain(&document, Surface::Command, style.unicode, None);
        let text = format!(
            "{shown}\n{}",
            crate::plan::dry_run_end(refusal.is_none().then_some(hint), false)
        );
        output::print(&style.symbols(&text))?;
        if let Some(failure) = &refusal {
            failure.print_text();
        }
    }
    Ok(refusal.map_or(0, |failure| failure.status()))
}

/// The failure of the refusal of `op` on `graph`, with its error document.
fn refused(r: &Refusal, op: &Call, graph: &Path) -> Failure {
    failure::refused(r, message::PythonCall::Call(op), graph).on_existing_file()
}

/// What a kernel's failure means for the person who ran it within `limits`.
fn kernel_failure(e: RunError, op: &Call, graph: &Path, limits: Limits) -> Failure {
    match e {
        RunError::Unsupported(why) => {
            let name = graph.display().to_string();
            let why = message::cannot(why);
            let message = message::unsupported(Surface::Command, op.name(), &name, why, Vec::new());
            (Failure::of_class(message).about(graph)).on_existing_file()
        }
        RunError::Threads(e) => failure::threads(&e),
        // Nothing asks for it: a signal ends the process.
        RunError::Stopped => failure::internal("The run was stopped."),
        RunError::Refused(r) => refused(&r, op, graph),
        RunError::BeyondPlan { refused, counted } => {
            failure::beyond_plan(op.name(), limits, &refused, counted, graph).on_existing_file()
        }
        RunError::Kernel(Error::Memory(e)) => {
            failure::memory(op.name(), limits, &e, false).on_existing_file()
        }
        RunError::Kernel(Error::Argument(why)) => Failure::new(
            "UsageError",
            format!("{} cannot use its parameters ({why}).", op.name()),
            failure::USAGE,
        )
        .ways(vec![("everygraph run --help".into(), String::new())])
        .on_existing_file(),
        RunError::Kernel(Error::Read(e)) => graph::read_error(graph, &e),
        RunError::Kernel(other) => failure::corrupt(graph, &other),
        RunError::Stored(e) => graph::container_error(graph, &e),
    }
}

/// How many of the `rows` rows of a result the call shows: `--top N`, else 10 on a
/// terminal and in a document, and every row when piped.
fn shown_rows(args: &Args, rows: usize) -> usize {
    let piped = !crate::render::stdout().terminal && !args.common.json;
    let shown = args.top.unwrap_or(if piped { rows } else { SHOWN });
    shown.min(rows)
}

/// The rows of `table` to show, as many of those `among` as [`shown_rows`] says: the first by
/// `order`, as Python's `top` gives them (`docs/api-sketch.md` § 2.12), or those of the table. The
/// order of the rows is held in `memory`, within `limits`.
fn shown<'o>(
    (table, names): (&'o Table, &'o EdgeNames),
    args: &Args,
    (order, among): (Option<First>, Range<usize>),
    (memory, limits): (&Memory, Limits),
) -> Result<Shown<'o>, Failure> {
    let n = shown_rows(args, among.len());
    let domain = table.schema().domain;
    let rows = match order {
        // The rows of a query that has the first ones alone are in their order.
        Some(first) if domain == Domain::Nodes || args.is_query() && table.ranked.is_none() => {
            let ranked = table.top(first, &among, n, memory);
            Rows::Chosen(ranked.map_err(|e| failure::overrun("--top", limits, &e, false))?)
        }
        _ => Rows::First(among.start..among.start + n),
    };
    Ok(Shown {
        table,
        times: table::times(table, &rows, names),
        names,
        rows,
        among,
        order,
        limits,
    })
}

/// The dim lines under the table of the query `op` on `file`, on a terminal: which rows it shows of
/// all that there are, by what they are ranked, the direction of the edges that it followed, and
/// the columns `hidden` for want of room.
fn query_footer(file: &GraphFile<MmapSource>, op: &Call, shown: &Shown<'_>, hidden: &[String]) {
    let style = crate::render::stderr();
    let (dot, graph) = (style.dot(), file.graph());
    let schema = shown.table.schema();
    let total = (shown.table.ranked).unwrap_or(shown.table.rows() as u64);
    let rows = counted(total, "row", "rows");
    let ranked = shown
        .order
        .filter(|first| !matches!(first, First::Order(_)));
    let first = ranked.map_or_else(String::new, |first| {
        let spec = schema.columns.iter().find(|c| c.name == first.column());
        let column = spec.map_or(first.column(), |spec| shown.names.name(schema, spec));
        format!(", the {} {column} first", first.name())
    });
    let mut parts = vec![match total {
        0 => rows,
        _ => format!("{} of {rows} shown{first}", count(shown.rows.len() as u64)),
    }];
    let direction = match op.args().value("direction") {
        Some(Arg::Choice(direction)) if graph.directed() => Some(*direction),
        _ => None,
    };
    if let Some(direction) = direction {
        parts.push(format!("direction {direction}"));
    } else if op
        .needs(graph.directed())
        .is_ok_and(|n| n.uses(Representation::InLists))
    {
        parts.push("either direction".to_owned());
    }
    let mut whole = Vec::new();
    if !hidden.is_empty() {
        whole.push(format!("not shown: {}", hidden.join(", ")));
        whole.push(format!("all with --out {}.parquet", dashed(op.name())));
    }
    let mut text = String::new();
    for parts in [parts, whole] {
        if !parts.is_empty() {
            text.push('\n');
            text.push_str(&everygraph_host::text::wrap_parts(&parts, dot, WIDTH));
        }
    }
    // An empty table alone would read as "nobody".
    let mut given = op.args().given();
    let other = (total == 0).then(|| match direction {
        Some("in") => Some(("out", graph.index())),
        Some("out") => Some(("in", graph.in_index()?)),
        _ => None,
    });
    if let (Some((other, index)), Some(node), None) = (other.flatten(), given.next(), given.next())
        && let degree @ 1.. = index.degree(NodeId::new(node))
    {
        let neighbours = counted(degree.into(), "neighbour", "neighbours");
        text.push_str(&format!(
            "\n  {neighbours} in the other direction: --direction {other}"
        ));
    }
    let _ = writeln!(io::stderr(), "{}", style.dim(&text));
}

/// The dim lines under a table on a terminal, on standard error (M-10, § 6.3): which rows
/// it shows of the result of `op` and by what they are weighted; the words of its columns; and
/// the columns `hidden` for want of room, with where the whole result is, in the graph's
/// file where that has it: `Some` of whether it was there before.
fn footer(args: &Args, op: &Call, shown: &Shown<'_>, hidden: &[String], kept: Option<bool>) {
    let style = crate::render::stderr();
    let dot = style.dot();
    let schema = shown.table.schema();
    let file = progress::file_name(&args.graph);
    let first = match shown.order {
        Some(First::Highest(column)) => format!(", the highest {column} first"),
        Some(First::Lowest(column)) => format!(", the lowest {column} first"),
        Some(First::Groups(_) | First::Order(_)) | None => String::new(),
    };
    let rows = counted(shown.among.len() as u64, "row", "rows");
    let of_type = (args.node_type.as_ref()).map_or_else(String::new, |name| format!(" of {name}"));
    let mut rows = vec![format!(
        "{} of {rows}{of_type} shown{first}",
        count(shown.rows.len() as u64)
    )];
    let weight = op.args().column();
    rows.extend(weight.map(weighted_by));
    if kept.is_none() {
        let why = match args.asked.keep {
            Keep::Apart => ", as asked",
            Keep::Keep | Keep::Again => ": the next call computes it again",
        };
        rows.push(format!("not kept in {file}{why}"));
    }
    let weight = printable(weight.unwrap_or_default());
    let words = (schema.words.iter())
        .filter(|word| schema.columns.iter().any(|c| word.names(c.name)))
        .map(|word| format!("{}: {}", word.name, word.of(&weight)))
        .collect();
    let mut whole = Vec::new();
    if let Some(cached) = kept {
        let how = if cached { " (cached)" } else { "" };
        whole.push(format!("full result: {file}{how}"));
    }
    let out = format!("--out {}.parquet", op.name());
    let every = match (schema.domain, hidden) {
        (Domain::Nodes, []) => format!("export with {out}"),
        (Domain::Nodes, _) => {
            whole.push(format!("not shown: {}", hidden.join(", ")));
            format!("all with {out}")
        }
        // The rows are groups, and the file has a row for each node.
        _ => format!("each node's {}: {out}", schema.columns[0].name),
    };
    whole.push(every);
    let mut text = String::new();
    for parts in [rows, words, whole] {
        if !parts.is_empty() {
            text.push('\n');
            text.push_str(&everygraph_host::text::wrap_parts(&parts, dot, WIDTH));
        }
    }
    let _ = writeln!(io::stderr(), "{}", style.dim(&text));
}

/// What a run did, for its document.
struct Done<'a> {
    op: &'a Call,
    asked: &'a ParsedCall,
    output: &'a Table,
    shown: &'a Shown<'a>,
    stored_in: Option<String>,
    cached: bool,
    directed: bool,
    ran_on: &'a RanOn,
    /// How it was cut short.
    cut: Option<Truncated>,
    /// How many of the nodes given are not in the graph, where it takes several.
    unknown: Option<u64>,
}

impl Done<'_> {
    /// The parameters as the user gave them, with their types (§ 5.3): a node as typed,
    /// a node set as whether it was given, the weight of § 2.4 as `true`, `false` or the
    /// column named, and each flag of the name, as Python records them.
    fn parameters(&self) -> Value {
        let mut parameters = serde_json::Map::new();
        for (p, value) in self.op.args().iter() {
            let value = match value {
                _ if p.column => match &self.asked.weight {
                    Some((_, Weight::Column(name))) => json!(name),
                    weight => json!(!matches!(weight, Some((_, Weight::Pairs)))),
                },
                // It ranked every row, and had no limit.
                Arg::Int(_) if p.name == LIMIT && self.op.args().shown().is_some() => Value::Null,
                Arg::Node(_) => json!(
                    self.asked
                        .nodes
                        .iter()
                        .find(|(name, _)| *name == p.name)
                        .map(|(_, text)| text)
                ),
                Arg::Real(x) => json!(x),
                Arg::Count(x) => json!(x),
                Arg::Int(x) => json!(x),
                Arg::Bool(b) => json!(b),
                Arg::Choice(c) => json!(c),
                Arg::Text(t) => json!(t),
                Arg::Nodes(_) => json!(true),
                Arg::Unset if p.ty == Type::Nodes => json!(false),
                Arg::Unset => Value::Null,
            };
            parameters.insert(p.name.to_owned(), value);
        }
        for &(flag, on) in &self.asked.flags {
            parameters.insert(flag.to_owned(), json!(on));
        }
        Value::Object(parameters)
    }

    /// Writes the result document (`urn:everygraph:schema:result:1`,
    /// `docs/api-sketch.md` § 5.3) to `out`, its keys in the schema's order and its rows
    /// written a row at a time, never held whole.
    fn write<S: ByteSource>(
        &self,
        args: &Args,
        nodes: &Nodes<'_, S>,
        memory: &Memory,
        out: &mut impl Write,
        corrupt: &dyn Fn(DictionaryError) -> Failure,
    ) -> Result<(), Failure> {
        let args_of = self.op.args();
        let projection = self
            .op
            .needs(self.directed)
            .is_ok_and(|n| n.reads(Representation::Projection));
        let direction = match args_of.value("direction") {
            Some(Arg::Choice(d)) => json!(d),
            _ if projection && self.directed => json!("ignored"),
            _ => Value::Null,
        };
        let mut meta = json!({
            "operation": self.op.name(),
            "parameters": self.parameters(),
            "deterministic": self.op.deterministic(),
            "version": self.op.entry().version,
            "weight": self.op.weight(),
            "direction": direction,
            "cached": self.cached,
        });
        for (fact, value) in self.output.facts() {
            meta[fact.name] = fact_json(value);
        }
        if let Some(unknown) = self.unknown {
            meta["unknown"] = json!(unknown);
        }
        meta["run"] = run::run_json(&self.output.run);
        if !self.cached {
            self.ran_on.put(&mut meta["run"]);
            // The process's peak as its system counts it, beside the ledger's
            // (`peak_memory_bytes`): what the validation matrix compares with the budget.
            if let Some(peak) = everygraph_io::process_peak() {
                meta["run"]["process_peak_bytes"] = json!(peak.bytes);
                meta["run"]["process_peak_kind"] = json!(peak.kind.name());
            }
        }
        let before = json!({
            "schema": 1,
            "result": self.op.name(),
            "graph": args.graph.display().to_string(),
            "view": null,
            "summary": summary_json(self.output),
            "columns": self.shown.names(nodes),
        });
        let ranked = self.shown.table.ranked;
        let whole = ranked.unwrap_or(self.output.rows() as u64);
        let limit = default_limit(self.asked, self.op).filter(|&limit| (limit as u64) < whole);
        let after = json!({
            "rows_returned": self.shown.rows.len(),
            "rows_total": ranked.unwrap_or(self.shown.among.len() as u64),
            "stored_in": self.stored_in,
            "whole": args.common.out.is_none().then(|| json!({
                "rows": whole,
                "command": whole_command(self.asked, &args.graph, limit.map(|_| whole)),
            })),
            "cached": self.cached,
            "truncated": self.cut.map(|cut| message::truncated(self.op, &cut)),
            "meta": meta,
        });
        // The keys of an object, without its braces.
        let keys = |object: &Value| {
            let text = object.to_string();
            text[1..text.len() - 1].to_owned()
        };
        let head = format!("{{{},\"rows\":", keys(&before));
        self.shown.json_rows(nodes, memory, (&head, out), corrupt)?;
        Pipe::new(out).send(|out| {
            writeln!(out, ",{}}}", keys(&after))?;
            out.flush()
        })
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::num::NonZeroUsize;
    use std::path::Path;

    use everygraph_core::{FileBytes, PROCESS_RESERVE, SystemMemory, reserve};
    use everygraph_engine::planner::{Machine, Origin, process_ledger};
    use everygraph_host::budget;
    use everygraph_host::text::shell_word;
    use serde_json::Value;

    use crate::args::{self, Command};
    use crate::failure;
    use crate::machine::Budgeted;
    use crate::operations::Names;

    /// The command `line` asks for.
    fn command(line: &[&str]) -> Command {
        let line: Vec<OsString> = line.iter().map(OsString::from).collect();
        args::parse(&line).ok().unwrap().ok().unwrap()
    }

    /// `run` or `explain` as `line` asks, on `machine`, with no budget from the
    /// environment: the exit status, or the error document.
    fn execute(line: &[&str], machine: &Machine) -> Result<u8, Value> {
        super::execute(&asked(line), machine).map_err(|failure| failure.document())
    }

    /// What `line`, a `run` or an `explain`, asks, with no budget from the environment.
    fn asked(line: &[&str]) -> super::Args {
        let (Command::Run(super::RunArgs(mut args))
        | Command::Explain(super::ExplainArgs(mut args))) = command(line)
        else {
            panic!("{line:?} is not a call");
        };
        if !line.contains(&"--memory") {
            args.common.memory = None;
        }
        args
    }

    /// The Python call of a stopped run (§ 5.4, `resume`) is the whole call: the nodes
    /// given, typed as the graph's identifiers, then every option given, by name.
    #[test]
    fn the_python_call_of_a_run_is_the_whole_call() {
        let asked = |line: &[&str]| {
            let (Command::Run(super::RunArgs(args)) | Command::Explain(super::ExplainArgs(args))) =
                command(line)
            else {
                panic!("{line:?} is not a call");
            };
            args.asked
        };
        let bfs = asked(&["run", "bfs", "g.eg", "5", "--max-hops", "3"]);
        assert_eq!(
            super::python_call(&bfs, &Names::default()),
            r#"g.bfs("5", max_hops=3)"#
        );
        let integers = Names(vec![(None, true)]);
        assert_eq!(super::python_call(&bfs, &integers), "g.bfs(5, max_hops=3)");
        // In a graph with types of node, the type is a part of the name.
        let types = [("user", true), ("film", false)];
        let types = Names(types.map(|(name, of)| (Some(name.to_owned()), of)).into());
        for (node, python) in [
            ("5", "5"),
            ("user:5", r#"("user", 5)"#),
            ("film:5", r#"("film", "5")"#),
            ("actor:5", r#""actor:5""#),
        ] {
            let bfs = asked(&["run", "bfs", "g.eg", node]);
            let call = super::python_call(&bfs, &types);
            assert_eq!(call, format!("g.bfs({python})"));
        }
        let line = ["run", "pagerank", "g.eg", "--damping", "0.5", "--no-weight"];
        assert_eq!(
            super::python_call(&asked(&line), &Names::default()),
            "g.pagerank(damping=0.5, weight=False)"
        );
        // The command that a result document names has every option, spelled as typed.
        assert_eq!(
            super::whole_command(&asked(&line), Path::new("my g.eg"), None),
            format!(
                "everygraph run pagerank {} --damping=0.5 --no-weight --out pagerank.parquet",
                shell_word("my g.eg")
            )
        );
        let line = ["run", "pagerank", "g.eg", "--personalize", "no such file"];
        assert!(
            super::python_call(&asked(&line), &Names::default())
                .starts_with("g.pagerank(personalize=[line for")
        );
        let line = ["explain", "components", "g.eg", "--strong"];
        assert_eq!(
            super::python_call(&asked(&line), &Names::default()),
            "g.components(strong=True)"
        );
        for (option, python, command) in [
            ("--no-keep", "keep=False", " --no-keep"),
            ("--recompute", "recompute=True", ""),
        ] {
            let kcore = asked(&["run", "kcore", "g.eg", option]);
            let call = format!("g.kcore({python})");
            assert_eq!(super::python_call(&kcore, &Names::default()), call);
            assert_eq!(
                super::whole_command(&kcore, Path::new("g.eg"), None),
                format!("everygraph run kcore g.eg{command} --out kcore.parquet")
            );
        }
        let line = ["run", "communities", "g.eg", "--fast", "--method", "leiden"];
        assert_eq!(
            super::python_call(&asked(&line), &Names::default()),
            r#"g.communities(method="leiden", deterministic=False)"#
        );
        assert_eq!(
            super::whole_command(&asked(&line), Path::new("g.eg"), None),
            "everygraph run communities g.eg --method=leiden --fast --out communities.parquet"
        );
    }

    /// A machine of 16 cores that states `available` bytes free of `total`.
    fn machine(total: u64, available: u64) -> Machine {
        let cores = NonZeroUsize::new(16).unwrap();
        Machine {
            cores,
            hardware_threads: cores,
            memory: Some(SystemMemory::new(total, available, None, None)),
            storage: None,
            pages: everygraph_io::PAGES.rounding(),
        }
    }

    /// The first way forward of an error document: what it types, and its note.
    fn way(refused: &Value) -> (&str, &str) {
        let way = &refused["ways_forward"][0];
        (
            way["command"].as_str().unwrap(),
            way["note"].as_str().unwrap(),
        )
    }

    /// What a call takes to open its graph, its set of nodes and the events of its entries is
    /// what its refusal counts before it: to the byte, where the pieces that a call has of its
    /// own are where the most is.
    ///
    /// It fails when the events are left out, of a call that weighs a pair or that only counts its
    /// edges, and when a set is counted for fewer nodes than its file has.
    #[test]
    fn what_a_call_opens_is_what_its_opening_counts() {
        let dir = crate::table::tests::Scratch::new("run-opens");
        let path = |name: &str| dir.join(name).display().to_string();
        // 30,000 pairs, each eight times.
        let n = 30_000_u64;
        let rows = (0..8 * n).map(|i| format!("{} {}\n", i % n, (i % n * 7 + 1) % n));
        std::fs::write(path("g.txt"), rows.collect::<String>()).unwrap();
        let set: String = (0..n).map(|i| format!("{i}\n")).collect();
        std::fs::write(path("set"), set).unwrap();
        let Command::Ingest(ingest) = command(&["ingest", &path("g.txt"), "--directed"]) else {
            panic!("not an ingest");
        };
        assert_eq!(crate::ingest::main(&ingest), 0);
        let (graph, set, idle) = (path("g.eg"), path("set"), machine(64 << 30, 60 << 30));
        let budgeted = Budgeted {
            bytes: budget::NO_LIMIT,
            from: Origin::Default,
            memory: idle.memory,
        };
        for (name, more, last) in [
            ("pagerank", &[][..], "adjacency events"),
            ("pagerank", &["--personalize", &set], "adjacency events"),
            (
                "pagerank",
                &["--personalize", &set, "--no-weight"],
                "set of nodes",
            ),
            // It counts the edges of a pair, and does not read them.
            ("degrees", &[], "adjacency events"),
        ] {
            let args = asked(&[&["run", name, &graph][..], more].concat());
            let (on, file) = crate::graph::map(&args.graph).ok().unwrap();
            let opening = super::opening(&args, &idle, (&on, &file), &budgeted);
            let counted = opening.ok().unwrap().holds;
            assert_eq!(
                counted.last().unwrap().0,
                last,
                "{name} {more:?}: {counted:?}"
            );
            let root = process_ledger(budget::NO_LIMIT, everygraph_io::PAGES).unwrap();
            let before = root.used();
            let ledger = (&root, budgeted.limits());
            let opened = super::planned(&args, &idle, (on, file), ledger, None, |_| Ok(()));
            assert!(opened.is_ok());
            let held: u64 = counted.iter().map(|(_, bytes)| bytes).sum();
            assert_eq!(root.peak() - before, held, "{name} {more:?}: {counted:?}");
        }
    }

    /// A default budget that holds no call (P-11) is refused with the figure of a budget that
    /// is typed: for all that the opening of the graph takes when it does not hold that, with the
    /// smallest budget of the call as its file tells it, and from there on with that budget, which
    /// then runs, and one byte less does not. The sweep takes what a control group leaves across
    /// every threshold: below the reserve of the threads, where the default is 0, and up to a
    /// default that holds the call. On a machine with less than a figure the way is the machine it
    /// needs.
    #[test]
    fn a_default_that_holds_no_call_is_refused_as_a_budget_that_is_typed() {
        let dir = crate::table::tests::Scratch::new("run");
        let path = |name: &str| dir.join(name).display().to_string();
        // 40,000 nodes named by integers 63 apart: an open graph of some hundred kB.
        let n = 40_000_u64;
        let text: String = (0..n)
            .map(|i| format!("{} {}\n", i * 63, (i * 7 + 1) % n * 63))
            .collect();
        std::fs::write(path("g.txt"), text).unwrap();
        let Command::Ingest(ingest) = command(&["ingest", &path("g.txt"), "--undirected"]) else {
            panic!("not an ingest");
        };
        assert_eq!(crate::ingest::main(&ingest), 0);
        let (graph, out) = (path("g.eg"), path("rows.csv"));
        let call = |more: &[&str], machine: &Machine| {
            let line = ["run", "components", &graph, "--out", &out, "--overwrite"];
            execute(&[&line[..], more].concat(), machine)
        };
        let gib = 1_u64 << 30;
        let idle = machine(64 * gib, 60 * gib);

        // Every call below is served the result that this one keeps in the file: one
        // plan for all of them.
        assert_eq!(call(&["--memory", "1GB"], &idle), Ok(0));
        // The smallest budget of the call, as the refusal of a typed budget names it.
        let typed = call(&["--memory", "20MB"], &idle).unwrap_err();
        let smallest = typed["smallest_budget_bytes"].as_u64().unwrap();
        assert!(smallest > reserve(1, FileBytes::NONE, 0), "{typed}");
        assert_eq!(call(&["--memory", &smallest.to_string()], &idle), Ok(0));
        let below = call(&["--memory", &(smallest - 1).to_string()], &idle).unwrap_err();
        assert_eq!(below["smallest_budget_bytes"], smallest, "{below}");

        // What opens the graph: the process's part of the reserve, and less than a megabyte.
        let typed = call(&["--memory", "17MB"], &idle).unwrap_err();
        assert_eq!(typed["smallest_budget_bytes"], Value::Null, "{typed}");
        let opening = typed["needs_bytes"].as_u64().unwrap();
        let process = reserve(1, FileBytes::NONE, 0);
        assert!((process..process + (1 << 20)).contains(&opening), "{typed}");

        let (mut unopened, mut named, mut ran) = (0, 0, 0);
        let sweep = [1, 16].into_iter().flat_map(|threads| {
            let all = reserve(threads, FileBytes::NONE, 0);
            let edges = [all - 1, all, opening - 1, opening, smallest - 1, smallest];
            let frees = (0..=4 * all).step_by(1 << 19).chain(edges);
            frees.map(move |free| (threads, all, free))
        });
        for (threads, all, free) in sweep {
            let mut here = machine(64 * gib, 60 * gib);
            here.memory = Some(SystemMemory::new(
                64 * gib,
                60 * gib,
                Some(8 * gib),
                Some(free),
            ));
            let default = here.memory.unwrap().default_budget(threads);
            assert_eq!(default, if free < all { 0 } else { free });
            let threads = threads.to_string();
            let refused = match call(&["--threads", &threads], &here) {
                Ok(status) => {
                    // A default that holds the call on the threads it takes.
                    assert!(status == 0 && default >= smallest, "{free} free");
                    ran += 1;
                    continue;
                }
                Err(refused) => refused,
            };
            assert_eq!(
                refused["error"], "InsufficientBudget",
                "{free} free: {refused}"
            );
            assert_eq!(refused["changed"], false, "{free} free: {refused}");
            let why = refused["why"].as_str().unwrap();
            assert_eq!(
                why.contains("The default budget is 0 B"),
                default == 0,
                "{free} free: {refused}"
            );
            let said = if default < opening {
                unopened += 1;
                assert_eq!(refused["needs_bytes"], opening, "{free} free: {refused}");
                assert_eq!(refused["smallest_budget_bytes"], Value::Null);
                "opens the graph; the run needs about this"
            } else {
                named += 1;
                assert_eq!(refused["smallest_budget_bytes"], smallest, "{free} free");
                "the smallest budget that works"
            };
            let (typed, note) = way(&refused);
            assert!(note.starts_with(said), "{free} free: {refused}");
            assert_eq!(refused["ways_forward"][0]["needs_bytes"], smallest);
            let memory = format!("--memory {}", everygraph_host::text::typed(smallest));
            assert_eq!(typed, memory, "{free} free: {refused}");
            // `explain` has no file to write: it is refused with the ways of the call
            // without `--out`, before its plan or with the plan it prints.
            let line = ["components", &graph, "--threads", &threads];
            let printed = execute(&[&["run"][..], &line].concat(), &here);
            match (execute(&[&["explain"][..], &line].concat(), &here), printed) {
                (Err(explained), Err(refused)) => {
                    assert!(default < opening, "{free} free: {explained}");
                    assert_eq!(explained["ways_forward"], refused["ways_forward"]);
                }
                (Ok(status), Err(_)) => assert_eq!(status, failure::NO_MEMORY, "{free} free"),
                (explained, printed) => assert_eq!(explained, printed, "{free} free"),
            }
        }
        assert!(
            unopened > 0 && named > 0 && ran > 0,
            "{unopened} {named} {ran}"
        );

        // A container that has less than what opens the graph: the machine it needs.
        let small = machine(PROCESS_RESERVE + (2 << 20), PROCESS_RESERVE + (1 << 20));
        let refused = call(&[], &small).unwrap_err();
        let typed = everygraph_host::text::typed(opening);
        let needs = format!(
            "a machine with at least {} of memory",
            typed.replace("MB", " MB")
        );
        assert_eq!(way(&refused).0, needs, "{refused}");
    }

    /// A call that writes its rows to a file, at the smallest budget its plan names,
    /// allocates no more beyond its ledger than the counted allocator's resolution while
    /// it runs and while it writes them, which its run fact `untracked_peak_bytes` leaves
    /// out: identifiers of 4,000 bytes, in every format, computed and then served from
    /// the graph file.
    #[test]
    fn a_call_writes_its_rows_within_its_smallest_budget() {
        use everygraph_core::untracked;

        use crate::table::tests::{RESOLUTION, Scratch, cycle, long};

        let dir = Scratch::new("run-written");
        let graph = cycle(&dir, "long", (1_000, false), long);
        let graph = graph.display().to_string();
        let idle = machine(64 << 30, 60 << 30);
        for format in ["parquet", "arrow", "csv", "json"] {
            let out = dir.join(format!("rows.{format}")).display().to_string();
            let call = |budget: &str| {
                let line = ["run", "pagerank", &graph, "--no-weight", "--threads", "1"];
                let more = ["--out", &out, "--overwrite", "--memory", budget];
                asked(&[&line[..], &more].concat())
            };
            let execute = |args: &super::Args| {
                super::execute(args, &idle).map_err(|failure| failure.document())
            };
            // A budget that opens the graph on one thread, and holds no call.
            let refused = execute(&call("20MB")).unwrap_err();
            let smallest = refused["smallest_budget_bytes"]
                .as_u64()
                .unwrap_or_else(|| panic!("{format}: {refused}"));
            // The words of the command are read before the call starts.
            let call = call(&smallest.to_string());
            let measure = untracked::Measure::start();
            assert_eq!(execute(&call), Ok(0), "{format}");
            let beyond = measure.peak().unwrap();
            assert!(
                beyond <= RESOLUTION,
                "{format}: {beyond} bytes beyond the ledger"
            );
        }
    }
}
