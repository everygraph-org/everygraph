// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The operations of the registry as the command line takes them (`docs/api-sketch.md`
//! § 5.1, § 5.2): a subcommand of `run` and of `explain` per name, or of `query` for those that
//! answer about the nodes given, its options, the help and the JSON usage, all derived from
//! `everygraph_engine::listing`. Nothing here names
//! an operation: a new entry of the registry is a new subcommand.
//!
//! A parameter is spelled by its type: a node that every call gives is an argument
//! after the graph (`NODE`); any other value is `--NAME VALUE`, its name with dashes; a
//! flag is `--NAME`, and when it is on by default its opposite is the word of § 2.4
//! (`--fast`) or `--no-NAME`; a flag that selects another entry of the name is
//! `--NAME` (`--strong`). The `weight` of § 2.4 is `--weight NAME` and `--no-weight`.
//! A set of nodes is `--NAME FILE`; the one that selects rows is not there yet. The nodes that a
//! query asks about are arguments too, or `--nodes-from FILE` in the place of one.

use std::path::PathBuf;

use clap::builder::PossibleValuesParser;
use clap::error::ErrorKind;
use clap::{Arg, ArgAction, ArgMatches, Command};
use everygraph_core::ByteSource;
use everygraph_engine::planner::Keep;
use everygraph_engine::{Listed, WEIGHT_COLUMN};
use everygraph_host::text::python_string;
use everygraph_ingest::ids::{Dictionary, KeyKind};
use everygraph_kernels::operation::{Literal, Param, Type, Value};
use serde_json::{Value as Json, json};

use crate::args;
use crate::failure::EXIT_STATUSES;
use crate::node_set::As;
use crate::render::{WIDTH, wrap};

/// The commands that take an operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Verb {
    /// `everygraph run NAME GRAPH`.
    Run,
    /// `everygraph explain NAME GRAPH`: the plan of the same `run`.
    Explain,
    /// `everygraph query NAME GRAPH NODE`.
    Query,
}

impl Verb {
    pub(crate) fn word(self) -> &'static str {
        match self {
            Self::Run => "run",
            Self::Explain => "explain",
            Self::Query => "query",
        }
    }

    /// The operations that it takes, as the registry lists them.
    pub(crate) fn listing(self) -> Vec<Listed> {
        let mut all = everygraph_engine::listing();
        all.retain(|listed| listed.entry.is_query() == (self == Self::Query));
        all
    }

    /// The names of those, as they are typed.
    pub(crate) fn names(self) -> Vec<String> {
        (self.listing().iter())
            .map(|listed| dashed(listed.entry.name))
            .collect()
    }
}

/// The argument that has the nodes typed for a [`Spelling::Asked`], and the option that has
/// files of them.
const ASKED: &str = "asked";
const NODES_FROM: &str = "nodes-from";

/// The words of § 2.4 for a flag that is on by default, turned off.
const OFF: [(&str, &str); 1] = [("deterministic", "fast")];

/// How the command line spells a parameter.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Spelling {
    /// An argument after the graph.
    Node,
    /// A node or a set of them: an argument after the graph, or `--nodes-from FILE`.
    Asked,
    /// `--NAME VALUE`, with the name of its value.
    Value(String),
    /// `--NAME`, and its opposite when it is on by default.
    Flag(Option<String>),
    /// `--weight NAME` and `--no-weight` (§ 2.4).
    Weight,
    /// `--NAME FILE`: a set of nodes, in a file.
    File,
    /// Not on the command line yet.
    Absent,
}

/// How the command line spells `p`, a parameter of `listed`. The one that selects the rows
/// of the result is not there yet.
fn spelling(listed: &Listed, p: &Param) -> Spelling {
    if p.column {
        return Spelling::Weight;
    }
    if listed.entry.rows == Some(p.name) {
        return Spelling::Absent;
    }
    match (p.ty, p.default) {
        (Type::Node, None) => Spelling::Node,
        (Type::Node, _) => Spelling::Absent,
        (Type::Nodes, None) => Spelling::Asked,
        (Type::Nodes, _) => Spelling::File,
        (Type::Bool, Some(Literal::Bool(true))) => {
            let off = OFF.iter().find(|(name, _)| *name == p.name).map_or_else(
                || format!("no-{}", dashed(p.name)),
                |(_, w)| (*w).to_owned(),
            );
            Spelling::Flag(Some(off))
        }
        (Type::Bool, _) => Spelling::Flag(None),
        (Type::Count | Type::Int, _) => Spelling::Value("N".into()),
        (Type::Real, _) => Spelling::Value("X".into()),
        (Type::Choice(choices), _) => Spelling::Value(choices.join("|")),
        (Type::Property, _) => Spelling::Value("NAME".into()),
    }
}

/// `name` as it is typed.
pub(crate) fn dashed(name: &str) -> String {
    name.replace('_', "-")
}

/// The identifier of the argument that turns flag `name` off.
fn off_id(name: &str) -> String {
    format!("{name}=off")
}

/// The parameters of the entries of `listed`'s name, each once, the entry's own first,
/// and its flags.
fn params(listed: &Listed) -> Vec<&'static Param> {
    let mut all: Vec<&'static Param> = Vec::new();
    let entries = std::iter::once(listed.entry).chain(listed.flags.iter().map(|(_, l)| l.entry));
    for entry in entries {
        for p in entry.params {
            if !all.iter().any(|q| q.name == p.name) {
                all.push(p);
            }
        }
    }
    all
}

/// The subcommands of `verb`: one per name of `listing`, each with its options and the
/// options of every command that computes.
pub(crate) fn subcommands(listing: &[Listed], verb: Verb) -> Vec<Command> {
    let help = help(listing, verb);
    listing
        .iter()
        .map(|listed| {
            let mut cmd = Command::new(dashed(listed.entry.name))
                .override_help(help.clone())
                .allow_negative_numbers(true)
                .arg(
                    Arg::new("graph")
                        .value_name("GRAPH")
                        .required(true)
                        .value_parser(clap::value_parser!(PathBuf)),
                );
            for p in params(listed) {
                cmd = match spelling(listed, p) {
                    Spelling::Node => cmd.arg(
                        Arg::new(p.name)
                            .value_name("NODE")
                            .required(true)
                            .allow_hyphen_values(true),
                    ),
                    Spelling::Asked => cmd,
                    Spelling::Value(name) => cmd.arg(value(p, name)),
                    Spelling::File => cmd.arg(
                        Arg::new(p.name)
                            .long(dashed(p.name))
                            .value_name("FILE")
                            .value_parser(clap::value_parser!(PathBuf)),
                    ),
                    Spelling::Flag(off) => {
                        let on = Arg::new(p.name)
                            .long(dashed(p.name))
                            .action(ArgAction::SetTrue);
                        match off {
                            Some(off) => cmd.arg(on).arg(
                                Arg::new(off_id(p.name))
                                    .long(off)
                                    .action(ArgAction::SetTrue)
                                    .conflicts_with(p.name),
                            ),
                            None => cmd.arg(on),
                        }
                    }
                    Spelling::Weight => cmd
                        .arg(Arg::new("weight").long("weight").value_name("NAME"))
                        .arg(
                            Arg::new("no-weight")
                                .long("no-weight")
                                .action(ArgAction::SetTrue)
                                .conflicts_with("weight"),
                        ),
                    Spelling::Absent => cmd,
                };
            }
            if asked_of(listed).next().is_some() {
                // A node that starts with a dash is after `--`: an option is never one.
                cmd = cmd
                    .arg(
                        Arg::new(ASKED)
                            .value_name("NODE")
                            .num_args(1..)
                            .required_unless_present(NODES_FROM),
                    )
                    .arg(
                        Arg::new(NODES_FROM)
                            .long(NODES_FROM)
                            .value_name("FILE")
                            .action(ArgAction::Append)
                            .value_parser(clap::value_parser!(PathBuf)),
                    );
            }
            for (flag, _) in &listed.flags {
                cmd = cmd.arg(
                    Arg::new(*flag)
                        .long(dashed(flag))
                        .action(ArgAction::SetTrue),
                );
            }
            if keeps(listed) {
                cmd = cmd
                    .arg(
                        Arg::new("no-keep")
                            .long("no-keep")
                            .action(ArgAction::SetTrue)
                            .conflicts_with("recompute"),
                    )
                    .arg(
                        Arg::new("recompute")
                            .long("recompute")
                            .action(ArgAction::SetTrue),
                    );
            }
            cmd = cmd.arg(
                Arg::new("top")
                    .long("top")
                    .value_name("N")
                    .value_parser(args::rows),
            );
            cmd = cmd.arg(Arg::new("by").long("by").value_name("COLUMN"));
            if verb != Verb::Query {
                cmd = cmd.arg(Arg::new("node-type").long("node-type").value_name("TYPE"));
            }
            if verb == Verb::Run {
                cmd = cmd.arg(
                    Arg::new("dry-run")
                        .long("dry-run")
                        .action(ArgAction::SetTrue),
                );
            }
            let threads = <args::Threads as clap::Args>::augment_args;
            match verb {
                Verb::Run => <args::Common as clap::Args>::augment_args(threads(cmd)),
                Verb::Explain => <args::Planned as clap::Args>::augment_args(threads(cmd)),
                Verb::Query => <args::Queried as clap::Args>::augment_args(cmd),
            }
        })
        .collect()
}

/// Whether a graph file keeps a result of the name of `listed`: its calls then take
/// `--no-keep` and `--recompute`.
fn keeps(listed: &Listed) -> bool {
    let entries = std::iter::once(listed).chain(listed.flags.iter().map(|(_, l)| l));
    entries.flat_map(|l| l.kept).any(|kept| kept)
}

/// The parameters of `listed` that are nodes or sets of them ([`Spelling::Asked`]).
fn asked_of(listed: &Listed) -> impl Iterator<Item = &'static Param> {
    let mut all = params(listed);
    all.retain(|p| spelling(listed, p) == Spelling::Asked);
    all.into_iter()
}

/// The option of `p`, whose value is named `name`.
fn value(p: &Param, name: String) -> Arg {
    let arg = Arg::new(p.name).long(dashed(p.name)).value_name(name);
    let arg = arg.required(p.default.is_none());
    match p.ty {
        Type::Count => arg.value_parser(args::count),
        Type::Int => arg.value_parser(args::int),
        Type::Real => arg.value_parser(args::real),
        Type::Choice(choices) => arg.value_parser(PossibleValuesParser::new(choices)),
        _ => arg,
    }
}

/// How the weight of § 2.4 was given.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Weight {
    /// Not given: what [`Param::weight_of`] makes of the declared weight column.
    Default,
    /// `--no-weight`: every connected pair counts 1.
    Pairs,
    /// `--weight NAME`.
    Column(String),
}

/// What was asked of an operation.
#[derive(Clone, Debug)]
pub(crate) struct ParsedCall {
    /// The command that asks.
    pub(crate) verb: Verb,
    /// Its name.
    pub(crate) name: &'static str,
    /// The values given, by parameter, each of its type; flags that select an entry
    /// among them.
    pub(crate) given: Vec<(&'static str, Value)>,
    /// The nodes given, by parameter, as typed.
    pub(crate) nodes: Vec<(&'static str, String)>,
    /// The file of each set of nodes given, by parameter.
    pub(crate) files: Vec<(&'static str, PathBuf)>,
    /// The weight and its parameter, when the operation takes one.
    pub(crate) weight: Option<(&'static Param, Weight)>,
    /// Each flag that selects another entry of the name, and whether it was given.
    pub(crate) flags: Vec<(&'static str, bool)>,
    /// What it does with a kept result.
    pub(crate) keep: Keep,
}

impl ParsedCall {
    /// The parameter that has several nodes typed for it, and those.
    pub(crate) fn several(&self) -> Option<(&'static str, Vec<&str>)> {
        let (name, _) = self.nodes.first()?;
        let of: Vec<&str> = (self.nodes.iter())
            .filter(|(of, _)| of == name)
            .map(|(_, text)| text.as_str())
            .collect();
        (of.len() > 1).then_some((*name, of))
    }

    /// Whether a query asks about several nodes, or about those of a file.
    pub(crate) fn asks_many(&self) -> bool {
        self.verb == Verb::Query && (self.several().is_some() || !self.files.is_empty())
    }

    /// What the nodes of its files are for.
    pub(crate) fn nodes_are(&self) -> As {
        match self.verb {
            Verb::Run | Verb::Explain => As::Set,
            Verb::Query => As::Asked,
        }
    }
}

/// How the nodes of a graph are named: whether the identifiers of each type are integers, with
/// the name of the type; one without a name for a graph without types.
#[derive(Clone, Debug)]
pub(crate) struct Names(pub(crate) Vec<(Option<String>, bool)>);

impl Default for Names {
    /// Those of a graph that is not open yet: text.
    fn default() -> Self {
        Self(vec![(None, false)])
    }
}

impl Names {
    /// Those of `dictionary`.
    pub(crate) fn of<S: ByteSource>(dictionary: &Dictionary<'_, S>) -> Self {
        let sets = dictionary.sets().iter();
        let of = sets.map(|of| {
            let integers = of.set().kind() == KeyKind::Integers;
            (of.name().map(str::to_owned), integers)
        });
        Self(of.collect())
    }

    /// The names of the types.
    pub(crate) fn types(&self) -> impl Iterator<Item = &str> {
        self.0.iter().filter_map(|(name, _)| name.as_deref())
    }

    /// Whether identifiers of some type are integers.
    pub(crate) fn are_integers(&self) -> bool {
        self.0.iter().any(|&(_, integers)| integers)
    }

    /// The type that the node `text`, as typed, starts with, and its identifier: a number where
    /// those of the type are integers, else text.
    fn parts<'t>(&self, text: &'t str) -> (Option<&'t str>, Json) {
        let typed = text.split_once(':').and_then(|(name, id)| {
            let mut types = self.0.iter();
            let of = types.find(|(of, _)| of.as_deref() == Some(name))?;
            Some((Some(name), id, of.1))
        });
        let (name, id, integers) = typed.unwrap_or((None, text, self.are_integers()));
        let number = (id.parse::<i64>().map(Json::from))
            .or_else(|_| id.parse::<u64>().map(Json::from))
            .ok()
            .filter(|_| integers);
        (name, number.unwrap_or_else(|| id.into()))
    }

    /// The node `text`, as typed, in the document of a plan: a number where the identifiers are
    /// integers, else text.
    pub(crate) fn document(&self, text: &str) -> Json {
        match self.parts(text) {
            (None, node) => node,
            (Some(_), _) => text.into(),
        }
    }

    /// The node `text`, as typed, in Python: `("film", 1)` where it gives a type.
    pub(crate) fn python(&self, text: &str) -> String {
        match self.parts(text) {
            (None, node) => node.to_string(),
            (Some(name), node) => format!("({}, {node})", python_string(name)),
        }
    }
}

/// What `matches`, the matches of the subcommand `name` of `verb`, one of `listing`, ask.
///
/// # Errors
///
/// More nodes than the operation has a place for, or fewer.
pub(crate) fn asked(
    listing: &[Listed],
    (verb, name): (Verb, &str),
    matches: &ArgMatches,
) -> Result<ParsedCall, clap::Error> {
    let listed = (listing.iter()).find(|l| dashed(l.entry.name) == name);
    let listed = listed.ok_or_else(|| clap::Error::new(ErrorKind::MissingSubcommand))?;
    let mut asked = ParsedCall {
        verb,
        name: listed.entry.name,
        given: Vec::new(),
        nodes: Vec::new(),
        files: Vec::new(),
        weight: None,
        flags: Vec::new(),
        keep: Keep::Keep,
    };
    if keeps(listed) {
        if matches.get_flag("no-keep") {
            asked.keep = Keep::Apart;
        } else if matches.get_flag("recompute") {
            asked.keep = Keep::Again;
        }
    }
    for p in params(listed) {
        match spelling(listed, p) {
            Spelling::Node => {
                if let Some(text) = matches.get_one::<String>(p.name) {
                    asked.nodes.push((p.name, text.clone()));
                }
            }
            Spelling::Value(_) => {
                let given = match p.ty {
                    Type::Count => matches.get_one::<u32>(p.name).map(|x| Value::Count(*x)),
                    Type::Int => matches.get_one::<i64>(p.name).map(|x| Value::Int(*x)),
                    Type::Real => matches.get_one::<f64>(p.name).map(|x| Value::Real(*x)),
                    Type::Choice(choices) => matches
                        .get_one::<String>(p.name)
                        .and_then(|c| choices.iter().find(|x| **x == c.as_str()))
                        .map(|c| Value::Choice(c)),
                    _ => matches
                        .get_one::<String>(p.name)
                        .map(|t| Value::Text(t.clone())),
                };
                asked.given.extend(given.map(|v| (p.name, v)));
            }
            Spelling::Flag(off) => {
                if matches.get_flag(p.name) {
                    asked.given.push((p.name, Value::Bool(true)));
                } else if off.is_some() && matches.get_flag(&off_id(p.name)) {
                    asked.given.push((p.name, Value::Bool(false)));
                }
            }
            Spelling::Weight => {
                let weight = match matches.get_one::<String>("weight") {
                    Some(column) => Weight::Column(column.clone()),
                    None if matches.get_flag("no-weight") => Weight::Pairs,
                    None => Weight::Default,
                };
                asked.weight = Some((p, weight));
            }
            Spelling::File => {
                let file = matches.get_one::<PathBuf>(p.name);
                asked.files.extend(file.map(|f| (p.name, f.clone())));
            }
            Spelling::Asked | Spelling::Absent => {}
        }
    }
    let about: Vec<_> = asked_of(listed).collect();
    if !about.is_empty() {
        let typed = matches.get_many::<String>(ASKED).unwrap_or_default();
        let files = matches.get_many::<PathBuf>(NODES_FROM).unwrap_or_default();
        let (typed, files) = (typed.cloned(), files.cloned());
        let wrong = |what: &str| Err(clap::Error::raw(ErrorKind::WrongNumberOfValues, what));
        match (about.as_slice(), typed.len(), files.len()) {
            ([all], _, 0) => asked.nodes.extend(typed.map(|node| (all.name, node))),
            ([all], 0, 1) => asked.files.extend(files.map(|file| (all.name, file))),
            ([_], ..) => return wrong("the nodes are either typed or in one --nodes-from FILE"),
            (places, nodes, sets) if nodes + sets == places.len() => {
                let mut places = places.iter().map(|p| p.name);
                asked.nodes.extend(places.by_ref().take(nodes).zip(typed));
                asked.files.extend(places.zip(files));
            }
            _ => {
                return wrong(
                    "this takes two nodes, or --nodes-from FILE in the place of one or of both",
                );
            }
        }
    }
    for (flag, _) in &listed.flags {
        let on = matches.get_flag(flag);
        if on {
            asked.given.push((flag, Value::Bool(true)));
        }
        asked.flags.push((flag, on));
    }
    Ok(asked)
}

/// The options of `asked` as words of a command, each value after `=`, so that one that
/// starts with `-` is no option; without `--recompute`, which asks for no other result.
pub(crate) fn options(asked: &ParsedCall) -> Vec<String> {
    let mut words = Vec::new();
    for (name, value) in &asked.given {
        let off = OFF.iter().find(|(flag, _)| flag == name);
        words.push(match value {
            Value::Bool(true) => format!("--{}", dashed(name)),
            Value::Bool(false) => off.map_or_else(
                || format!("--no-{}", dashed(name)),
                |(_, word)| format!("--{word}"),
            ),
            Value::Count(x) => format!("--{}={x}", dashed(name)),
            Value::Int(x) => format!("--{}={x}", dashed(name)),
            Value::Real(x) => format!("--{}={x:?}", dashed(name)),
            Value::Choice(x) => format!("--{}={x}", dashed(name)),
            Value::Text(x) => format!("--{}={x}", dashed(name)),
            // Nodes are typed as text or are in a file, never a value.
            Value::Unset | Value::Node(_) | Value::Nodes(_) => continue,
        });
    }
    for (name, file) in &asked.files {
        let option = match asked.verb {
            Verb::Query => NODES_FROM.to_owned(),
            Verb::Run | Verb::Explain => dashed(name),
        };
        words.push(format!("--{option}={}", file.display()));
    }
    match &asked.weight {
        Some((_, Weight::Column(column))) => words.push(format!("--weight={column}")),
        Some((_, Weight::Pairs)) => words.push("--no-weight".to_owned()),
        Some((_, Weight::Default)) | None => {}
    }
    if asked.keep == Keep::Apart {
        words.push("--no-keep".to_owned());
    }
    words
}

/// Which results of `listing` a graph file keeps, in words.
fn keeping(listing: &[Listed]) -> String {
    let of = |kept: [bool; 2]| {
        let names: Vec<&str> = (listing.iter())
            .filter(|l| l.kept == kept)
            .map(|l| l.entry.name)
            .collect();
        match names.split_last() {
            None => None,
            Some((last, [])) => Some((*last).to_owned()),
            Some((last, rest)) => Some(format!("{} and {last}", rest.join(", "))),
        }
    };
    let mut text = Vec::new();
    if let Some(names) = of([true, true]) {
        text.push(format!(
            "The result of {names} is kept in GRAPH, and the same call reads it from there."
        ));
    }
    for (kept, graph) in [
        ([true, false], "an undirected"),
        ([false, true], "a directed"),
    ] {
        if let Some(names) = of(kept) {
            text.push(format!("That of {names} is kept of {graph} graph only."));
        }
    }
    if let Some(names) = of([false, false]) {
        text.push(format!(
            "That of {names} is not kept: --out FILE writes it."
        ));
    }
    text.join(" ")
}

/// The help of `verb`, in the layout of the other commands'.
pub(crate) fn help(listing: &[Listed], verb: Verb) -> String {
    let node = listing
        .iter()
        .any(|l| params(l).iter().any(|p| spelling(l, p) == Spelling::Node));
    let mut text = match verb {
        Verb::Run => {
            let text = format!("Run a whole-graph algorithm. {}", keeping(listing));
            format!("{}\n", wrap("", 0, &text, WIDTH))
        }
        Verb::Explain => {
            "Show how a whole-graph algorithm would run, and run nothing.\n".to_owned()
        }
        Verb::Query => {
            let text = "Answer at once about particular nodes, from their lists alone. Nothing is \
                        kept in GRAPH.";
            format!("{}\n", wrap("", 0, text, WIDTH))
        }
    };
    text.push_str(&format!(
        "\nUsage\n  everygraph {} NAME GRAPH{} [OPTIONS]\n\nNames\n",
        verb.word(),
        match verb {
            Verb::Query => " NODE...",
            _ if node => " [NODE]",
            _ => "",
        }
    ));
    for listed in listing {
        let mut name = dashed(listed.entry.name);
        for p in params(listed) {
            match spelling(listed, p) {
                Spelling::Node | Spelling::Asked => name.push_str(" NODE"),
                _ => {}
            }
        }
        if asked_of(listed).count() == 1 {
            name.push_str("...");
        }
        text.push_str(&line(&name, listed.entry.doc));
    }
    text.push_str("\nOptions\n");
    let mut common = Vec::new();
    match verb {
        Verb::Run => common.extend([
            (
                "--top N",
                "the first N rows, ranked: the highest scores, the nearest nodes, or the \
                 largest communities or components (default: 10, also with --json; in a pipe all)",
            ),
            (
                "--by COLUMN",
                "rank the rows by this column of the result, the highest first",
            ),
            (
                "--node-type TYPE",
                "of the nodes of this type alone, in a graph with types of node; the \
                 calculation is of the whole graph",
            ),
            ("--dry-run", "print the plan, and run and write nothing"),
            (
                "--out FILE",
                "write the whole result, a row for each node, to FILE: .parquet, .arrow, \
                 .csv or .json",
            ),
            ("--overwrite", "replace FILE if it is in the way"),
        ]),
        Verb::Explain => common.extend([
            ("--top N", "the plan of run with --top N"),
            ("--by COLUMN", "the plan of run with --by COLUMN"),
            ("--node-type TYPE", "the plan of run with --node-type TYPE"),
            (
                "--out FILE",
                "the plan of run with --out FILE; nothing is written",
            ),
        ]),
        Verb::Query => common.extend([
            (
                "--top N",
                "the first N rows (default: 10, also with --json; in a pipe all): the pairs with \
                 the highest weight, or with the most edges; the nearest nodes",
            ),
            (
                "--by COLUMN",
                "rank the rows by this column of the result, the highest first",
            ),
            (
                "--out FILE",
                "write every row to FILE: .parquet, .arrow, .csv or .json",
            ),
            ("--overwrite", "replace FILE if it is in the way"),
        ]),
    }
    common.push(("--memory SIZE", "the memory budget, for example 8GB"));
    if verb != Verb::Query {
        common.push(("--threads N", "the most threads to use"));
    }
    common.push(match verb {
        Verb::Explain => ("--json", "print the plan document, with nothing around it"),
        Verb::Run | Verb::Query => (
            "--json",
            "print the result document, with nothing around it: the first rows and the summary; \
             --out has every row",
        ),
    });
    if verb == Verb::Run {
        common.push((
            "--progress plain",
            "progress as one line per finished phase, never redrawn",
        ));
    }
    common.push(("-h, --help", "this text"));
    for (option, doc) in common {
        text.push_str(&line(option, doc));
    }
    for listed in listing {
        let mut options = String::new();
        for p in params(listed) {
            match spelling(listed, p) {
                Spelling::Value(value) => {
                    let default = match p.default {
                        Some(Literal::Count(x)) => format!(" (default: {x})"),
                        Some(Literal::Int(x)) => format!(" (default: {x})"),
                        Some(Literal::Real(x)) => format!(" (default: {x:?})"),
                        Some(Literal::Choice(c)) => format!(" (default: {c})"),
                        _ => String::new(),
                    };
                    let option = format!("--{} {value}", dashed(p.name));
                    options.push_str(&line(&option, &format!("{}{default}", p.doc)));
                }
                Spelling::File => {
                    let doc = format!(
                        "{}. FILE has one identifier on each line, or is a CSV or TSV table \
                         with a column node",
                        p.doc
                    );
                    options.push_str(&line(&format!("--{} FILE", dashed(p.name)), &doc));
                }
                Spelling::Flag(off) => {
                    options.push_str(&line(&format!("--{}", dashed(p.name)), p.doc));
                    if let Some(off) = off {
                        options.push_str(&line(
                            &format!("--{off}"),
                            &format!("turns --{} off", dashed(p.name)),
                        ));
                    }
                }
                Spelling::Weight => {
                    let edges = p.weight_of(None) == Value::Choice("edges");
                    let (default, without) = if edges {
                        (
                            ", or without one its number of edges",
                            "every connected pair counts 1",
                        )
                    } else {
                        (", if it has one", "no column is read")
                    };
                    let doc = format!(
                        "{} (default: the weight column that the graph was read with{default})",
                        p.doc
                    );
                    options.push_str(&line("--weight NAME", &doc));
                    options.push_str(&line("--no-weight", without));
                }
                Spelling::Asked if !options.contains(NODES_FROM) => {
                    let doc = "nodes from FILE in the place of NODE, or - for the standard input: one \
                               identifier on each line, or a CSV or TSV table with a column node";
                    options.push_str(&line(&format!("--{NODES_FROM} FILE"), doc));
                }
                Spelling::Asked | Spelling::Node | Spelling::Absent => {}
            }
        }
        for (flag, flagged) in &listed.flags {
            options.push_str(&line(&format!("--{}", dashed(flag)), flagged.entry.doc));
        }
        if keeps(listed) {
            options.push_str(&line(
                "--no-keep",
                "neither read a kept result nor keep this one: GRAPH stays as it is",
            ));
            options.push_str(&line(
                "--recompute",
                "compute the result again, and keep it in place of the one in GRAPH",
            ));
        }
        if !options.is_empty() {
            let name = dashed(listed.entry.name);
            text.push_str(&format!("\nOptions of {name}\n{options}"));
        }
        if !listed.words.is_empty() {
            text.push_str(&format!("\nIn the columns of {}\n", listed.entry.name));
            for word in listed.words {
                text.push_str(&line(word.name, &word.of(WEIGHT_COLUMN)));
            }
        }
    }
    text.push_str("\nShort forms: -o for --out, -m for --memory");
    text.push_str(match verb {
        Verb::Query => ".\n",
        Verb::Run | Verb::Explain => ", -t for --threads.\n",
    });
    text.push_str(EXIT_STATUSES);
    text
}

/// One line of help: `what` in a column of 22, then `doc`, broken at 80 columns; on a
/// line of its own when `what` is wider.
fn line(what: &str, doc: &str) -> String {
    let lead = format!("  {what}");
    if lead.chars().count() > 22 {
        format!("{lead}\n{}\n", wrap(&" ".repeat(24), 24, doc, WIDTH))
    } else {
        format!("{}\n", wrap(&format!("{lead:<24}"), 24, doc, WIDTH))
    }
}

/// The JSON usage (`everygraph --json-usage`): every operation as
/// `everygraph_engine::Listed::to_json` gives it, each parameter and flag with how the
/// command line spells it: `option` (`--max-iter`), with `off` for the opposite of a
/// flag on by default, or `argument` (`NODE`) for a node that every call gives, or both where
/// a file of nodes takes its place, or neither when it is not on the command line yet; and
/// `command`, the words that ask for it.
pub(crate) fn usage(listing: &[Listed]) -> Json {
    let operations: Vec<Json> = listing
        .iter()
        .map(|listed| {
            let mut doc = listed.to_json();
            let spelled = |listed: &Listed, p: &Param, json: &mut Json| {
                let form = &mut json.as_object_mut().expect("a parameter is an object");
                match spelling(listed, p) {
                    Spelling::Node => {
                        form.insert("argument".into(), json!("NODE"));
                    }
                    Spelling::Asked => {
                        form.insert("argument".into(), json!("NODE"));
                        form.insert("option".into(), json!(format!("--{NODES_FROM}")));
                    }
                    Spelling::Value(_) | Spelling::File => {
                        form.insert("option".into(), json!(format!("--{}", dashed(p.name))));
                    }
                    Spelling::Flag(off) => {
                        form.insert("option".into(), json!(format!("--{}", dashed(p.name))));
                        if let Some(off) = off {
                            form.insert("off".into(), json!(format!("--{off}")));
                        }
                    }
                    Spelling::Weight => {
                        form.insert("option".into(), json!("--weight"));
                        form.insert("off".into(), json!("--no-weight"));
                    }
                    Spelling::Absent => {}
                }
            };
            spell(&mut doc, listed, &spelled);
            let verb = match listed.entry.is_query() {
                true => Verb::Query,
                false => Verb::Run,
            };
            doc["command"] = json!(format!("{} {}", verb.word(), dashed(listed.entry.name)));
            doc
        })
        .collect();
    json!({
        "schema": 1,
        "version": env!("CARGO_PKG_VERSION"),
        "commands": ["run", "explain", "query"],
        "operations": operations,
    })
}

/// Adds to `doc`, the JSON of `listed`, how each of its parameters and flags is spelled.
fn spell(doc: &mut Json, listed: &Listed, spelled: &dyn Fn(&Listed, &Param, &mut Json)) {
    if let Some(params) = doc["params"].as_array_mut() {
        for (p, json) in listed.entry.params.iter().zip(params) {
            spelled(listed, p, json);
        }
    }
    if let Some(flags) = doc["flags"].as_array_mut() {
        for ((flag, flagged), json) in listed.flags.iter().zip(flags) {
            let flagged_doc = &mut json[1];
            flagged_doc["option"] = json!(format!("--{}", dashed(flag)));
            spell(flagged_doc, flagged, spelled);
        }
    }
}

#[cfg(test)]
mod tests {
    use everygraph_kernels::operation::{Entry, Literal, Param, Value};

    use super::{Verb, asked, help, subcommands, usage};

    static PARAMS: [Param; 5] = [
        Param::node("from", "the node to start at"),
        Param::count("size", 3, "how many"),
        Param::choice("shape", &["round", "square"], "round", "its shape"),
        Param::flag("deterministic", true, "the same answer every time"),
        Param::flag("loud", false, "say more"),
    ];

    /// A toy entry, with the kernel of a real one that reads no parameter: what a crate
    /// of algorithms declares.
    fn toy() -> &'static Entry {
        let real = everygraph_engine::operations()
            .into_iter()
            .find(|e| e.name == "degrees")
            .unwrap();
        Box::leak(Box::new(Entry {
            name: "toy",
            flag: None,
            doc: "a toy operation",
            params: &PARAMS,
            ..*real
        }))
    }

    /// A toy entry of the registry appears in the help, the JSON usage and the parser of
    /// `run` and `explain`, with no code for it here.
    #[test]
    fn a_new_entry_is_a_new_subcommand() {
        let mut entries = everygraph_engine::operations();
        entries.push(toy());
        let listing = everygraph_engine::list(entries);
        let text = help(&listing, Verb::Run);
        for line in [
            "  toy NODE              a toy operation\n",
            "\nOptions of toy\n",
            "  --size N              how many (default: 3)\n",
            "  --shape round|square  its shape (default: round)\n",
            "  --deterministic       the same answer every time\n",
            "  --fast                turns --deterministic off\n",
            "  --loud                say more\n",
        ] {
            assert!(text.contains(line), "{line:?} in\n{text}");
        }
        assert!(help(&listing, Verb::Explain).contains("  toy NODE"));
        let json = usage(&listing);
        let op = json["operations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|o| o["name"] == "toy")
            .unwrap();
        let options: Vec<_> = op["params"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| {
                (
                    p["name"].clone(),
                    p.get("option").or(p.get("argument")).cloned(),
                )
            })
            .collect();
        assert_eq!(
            serde_json::to_value(options).unwrap(),
            serde_json::json!([
                ["from", "NODE"],
                ["size", "--size"],
                ["shape", "--shape"],
                ["deterministic", "--deterministic"],
                ["loud", "--loud"]
            ])
        );
        assert_eq!(op["params"][3]["off"], "--fast");
        for at in [Verb::Run, Verb::Explain] {
            let cli = clap::Command::new("everygraph")
                .subcommand(clap::Command::new("verb").subcommands(subcommands(&listing, at)));
            let line = ["everygraph", "verb", "toy", "g.eg", "x", "--size", "7"];
            let matches = cli.clone().try_get_matches_from(line).unwrap();
            let (_, verb) = matches.subcommand().unwrap();
            let (name, sub) = verb.subcommand().unwrap();
            let got = asked(&listing, (at, name), sub).unwrap();
            assert_eq!(got.nodes, [("from", "x".to_owned())]);
            assert_eq!(got.given, [("size", Value::Count(7))]);
            let line = ["everygraph", "verb", "toy", "g.eg", "x", "--fast", "--loud"];
            let matches = cli.try_get_matches_from(line).unwrap();
            let (_, verb) = matches.subcommand().unwrap();
            let (name, sub) = verb.subcommand().unwrap();
            let got = asked(&listing, (at, name), sub).unwrap();
            assert_eq!(
                got.given,
                [
                    ("deterministic", Value::Bool(false)),
                    ("loud", Value::Bool(true))
                ]
            );
            let given = got.given.into_iter().chain([("from", Value::Node(0))]);
            let call = toy().call(given).unwrap();
            assert_eq!(
                call.args().value("shape"),
                Some(&Value::from(Literal::Choice("round")))
            );
        }
    }
}
