// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Reading the command line with `clap`: the commands and the options that mean the same
//! on each (`docs/api-sketch.md` § 5.2). The help texts are the commands' own, laid out
//! as `docs/api-sketch.md` § 5.3 shows; `clap`'s errors become usage errors in the shape
//! of every other error (`docs/ux-contract.md` § 6.1), exit status 2.

use std::ffi::OsString;
use std::io::Write as _;
use std::num::NonZeroUsize;
use std::path::PathBuf;

use clap::error::{ContextKind, ErrorKind};
use clap::{CommandFactory as _, Parser, Subcommand, ValueEnum};
use everygraph_engine::nearest::nearest;
use everygraph_engine::planner::Origin;
use everygraph_host::message::MEMORY_VARIABLE;

use crate::failure::{Failure, usage};
use crate::operations::Verb;
use crate::render::parse_size;
use crate::{compact, export, info, ingest, map, open, operations, output, run, verify};

/// The command line.
#[derive(Debug, Parser)]
#[command(
    name = "everygraph",
    version,
    disable_version_flag = true,
    disable_help_subcommand = true,
    arg_required_else_help = true,
    override_help = crate::HELP
)]
struct Everygraph {
    /// Prints the version.
    #[arg(long, action = clap::ArgAction::Version)]
    version: Option<bool>,
    /// Prints the JSON usage.
    #[arg(long)]
    json_usage: bool,
    #[command(subcommand)]
    command: Option<Command>,
}

/// A command.
#[derive(Debug, Subcommand)]
pub(crate) enum Command {
    Ingest(ingest::Args),
    Run(run::RunArgs),
    Explain(run::ExplainArgs),
    Query(run::QueryArgs),
    Map(map::Args),
    Open(open::Args),
    Info(info::Args),
    Export(export::Args),
    Verify(verify::Args),
    Compact(compact::Args),
}

impl Command {
    /// The memory budget that it was given, of a command that takes one.
    fn memory_mut(&mut self) -> Option<&mut Option<Given>> {
        match self {
            Self::Ingest(a) => Some(&mut a.common.memory),
            Self::Run(a) => Some(&mut a.0.common_mut().memory),
            Self::Explain(a) => Some(&mut a.0.common_mut().memory),
            Self::Query(a) => Some(&mut a.0.common_mut().memory),
            Self::Export(a) => Some(&mut a.common.memory),
            Self::Map(a) => Some(&mut a.memory),
            Self::Open(_) | Self::Info(_) | Self::Verify(_) | Self::Compact(_) => None,
        }
    }
}

/// A memory budget the user gave: its bytes, the text as typed, and where it came from:
/// `--memory`, or `EVERYGRAPH_MEMORY` when no `--memory` is given (`docs/api-sketch.md`
/// § 2.4).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Given {
    pub(crate) bytes: u64,
    pub(crate) text: String,
    pub(crate) origin: Origin,
}

impl Given {
    /// The budget as the user wrote it: `--memory 8GB` or `EVERYGRAPH_MEMORY=8GB`.
    pub(crate) fn typed(&self) -> String {
        match self.origin {
            Origin::Environment => format!("{MEMORY_VARIABLE}={}", self.text),
            _ => format!("--memory {}", self.text),
        }
    }
}

/// The budget `EVERYGRAPH_MEMORY` gives, when it is set.
///
/// # Errors
///
/// A usage error for a value that is not a size.
pub(crate) fn environment() -> Result<Option<Given>, Failure> {
    let Some(value) = std::env::var_os(MEMORY_VARIABLE) else {
        return Ok(None);
    };
    let text = value.to_string_lossy().into_owned();
    match memory(&text) {
        Ok(given) => Ok(Some(Given {
            origin: Origin::Environment,
            ..given
        })),
        Err(reason) => Err(usage(
            format!("{MEMORY_VARIABLE}={text} is not {reason}."),
            "",
        )),
    }
}

/// How progress is shown (S-10).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, ValueEnum)]
pub(crate) enum Progress {
    /// Bars on a terminal, the piped form elsewhere.
    #[default]
    Auto,
    /// The piped form everywhere: one line per finished phase, never redrawn.
    Plain,
}

/// The options shared by the commands that write a file in a budget (`docs/api-sketch.md`
/// § 5.2).
#[derive(Clone, Debug, Default, clap::Args)]
pub(crate) struct Common {
    /// The memory budget: `--memory`, else `EVERYGRAPH_MEMORY`.
    #[arg(long, short = 'm', value_name = "SIZE", value_parser = memory)]
    pub(crate) memory: Option<Given>,
    #[arg(long)]
    pub(crate) json: bool,
    #[arg(long, short = 'o', value_name = "FILE")]
    pub(crate) out: Option<PathBuf>,
    #[arg(long)]
    pub(crate) overwrite: bool,
    #[arg(long, value_enum, default_value_t)]
    pub(crate) progress: Progress,
}

/// The options of `explain`, which writes nothing and shows no progress: those of
/// [`Common`] that change a plan, and `--json`. `--out` is planned, not written.
#[derive(Clone, Debug, clap::Args)]
pub(crate) struct Planned {
    #[arg(long, short = 'm', value_name = "SIZE", value_parser = memory)]
    memory: Option<Given>,
    #[arg(long)]
    json: bool,
    #[arg(long, short = 'o', value_name = "FILE")]
    out: Option<PathBuf>,
}

/// The options of `query`, which shows no progress: the others of [`Common`].
#[derive(Clone, Debug, clap::Args)]
pub(crate) struct Queried {
    #[arg(long, short = 'm', value_name = "SIZE", value_parser = memory)]
    memory: Option<Given>,
    #[arg(long)]
    json: bool,
    #[arg(long, short = 'o', value_name = "FILE")]
    out: Option<PathBuf>,
    #[arg(long)]
    overwrite: bool,
}

/// The option of the commands that compute on more threads than one.
#[derive(Clone, Copy, Debug, Default, clap::Args)]
pub(crate) struct Threads {
    #[arg(long, short = 't', value_name = "N", value_parser = threads)]
    pub(crate) threads: Option<NonZeroUsize>,
}

impl From<Planned> for Common {
    fn from(p: Planned) -> Self {
        Self {
            memory: p.memory,
            json: p.json,
            out: p.out,
            ..Self::default()
        }
    }
}

impl From<Queried> for Common {
    fn from(q: Queried) -> Self {
        Self {
            memory: q.memory,
            json: q.json,
            out: q.out,
            overwrite: q.overwrite,
            ..Self::default()
        }
    }
}

impl Common {
    /// `--progress=plain`.
    pub(crate) fn plain(&self) -> bool {
        self.progress == Progress::Plain
    }
}

pub(crate) fn memory(text: &str) -> Result<Given, String> {
    parse_size(text)
        .map(|bytes| Given {
            bytes,
            text: text.to_owned(),
            origin: Origin::Argument,
        })
        .ok_or_else(|| "a size, such as 8GB".to_owned())
}

fn threads(text: &str) -> Result<NonZeroUsize, String> {
    text.parse()
        .map_err(|_| "a positive whole number".to_owned())
}

/// A whole number of either sign: an option of type `int` (`--seed`). Its range is the
/// registry's.
pub(crate) fn int(text: &str) -> Result<i64, String> {
    text.parse().map_err(|_| "a whole number".to_owned())
}

/// A count: `--top`, `--max-iter`, `--max-hops`.
pub(crate) fn count(text: &str) -> Result<u32, String> {
    text.parse()
        .map_err(|_| "a whole number of at least 0".to_owned())
}

/// `--top`.
pub(crate) fn rows(text: &str) -> Result<usize, String> {
    text.parse()
        .map_err(|_| "a whole number of at least 0".to_owned())
}

/// A real number: `--damping`, `--tol`. Its range is the registry's.
pub(crate) fn real(text: &str) -> Result<f64, String> {
    text.parse().map_err(|_| "a number".to_owned())
}

/// The command asked for, or the exit status when the help, the version or the JSON
/// usage was printed.
///
/// # Errors
///
/// A usage error for a command line that cannot be understood.
pub(crate) fn parse(args: &[OsString]) -> Result<Result<Command, u8>, Failure> {
    let all = std::iter::once(OsString::from("everygraph")).chain(args.iter().cloned());
    match Everygraph::try_parse_from(all) {
        Ok(cli) if cli.json_usage && cli.command.is_some() => Err(usage(
            "--json-usage cannot be used with a command.".into(),
            "",
        )),
        Ok(cli) if cli.json_usage => {
            let usage = operations::usage(&everygraph_engine::listing());
            output::document(&usage)?;
            Ok(Err(0))
        }
        Ok(cli) => {
            let mut command = cli
                .command
                .ok_or_else(|| usage("everygraph needs a COMMAND.".into(), ""))?;
            if let Some(memory) = command.memory_mut().filter(|memory| memory.is_none()) {
                *memory = environment()?;
            }
            if let Command::Ingest(asked) = &command {
                asked.complete()?;
            }
            Ok(Ok(command))
        }
        Err(e) => match e.kind() {
            ErrorKind::DisplayHelp | ErrorKind::DisplayVersion => {
                output::print(&crate::render::stdout().symbols(&e.to_string()))?;
                Ok(Err(0))
            }
            ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand if args.is_empty() => {
                let help = crate::render::stderr().symbols(&e.to_string());
                let _ = std::io::stderr().write_all(help.as_bytes());
                Ok(Err(2))
            }
            _ => Err(from_clap(&e, args)),
        },
    }
}

/// An option of `command`, such as `run pagerank`, that `option` is near to.
fn near_option(option: &str, command: &str) -> Option<String> {
    let mut everygraph = Everygraph::command();
    everygraph.build();
    let words = command.split_whitespace();
    let of = words.fold(&everygraph, |of, word| {
        of.find_subcommand(word).unwrap_or(of)
    });
    let options = of.get_arguments().filter(|a| !a.is_hide_set());
    let near = nearest(
        option.strip_prefix("--")?,
        options.filter_map(clap::Arg::get_long),
    )?;
    Some(format!("--{near}"))
}

/// A command that `word` is near to; an operation has the whole command that runs it.
fn near_command(word: &str) -> Option<String> {
    let everygraph = Everygraph::command();
    let of = [Verb::Run, Verb::Query].map(|verb| (verb, verb.names()));
    let commands = everygraph.get_subcommands().map(clap::Command::get_name);
    let names = of.iter().flat_map(|(_, names)| names).map(String::as_str);
    let near = nearest(word, commands.chain(names))?;
    let verb = of
        .iter()
        .find(|(_, names)| names.iter().any(|name| name == near));
    Some(verb.map_or_else(
        || near.to_owned(),
        |(verb, _)| format!("everygraph {} {near}", verb.word()),
    ))
}

/// The sentence of a name that does not exist, with the one it may have been meant to be.
fn unknown(kind: &str, name: &str, near: Option<String>) -> String {
    near.map_or_else(
        || format!("Unknown {kind} {name}."),
        |near| format!("Unknown {kind} {name}: did you mean {near}?"),
    )
}

/// The usage error of a `clap` error, in the words of the contract.
fn from_clap(e: &clap::Error, args: &[OsString]) -> Failure {
    // The words from the command on: the options of `everygraph` itself come first.
    let words: Vec<String> = args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .skip_while(|w| w.starts_with('-'))
        .collect();
    let verb = [Verb::Run, Verb::Explain, Verb::Query]
        .into_iter()
        .find(|verb| words.first().is_some_and(|word| word == verb.word()));
    let names = verb.map(Verb::names).unwrap_or_default();
    let verb = verb.map(Verb::word);
    let command = match (verb, words.first().map(String::as_str)) {
        (Some(verb), _) => (words.get(1).filter(|&w| names.contains(w)))
            .map_or_else(|| verb.to_owned(), |name| format!("{verb} {name}")),
        (
            None,
            Some(c @ ("ingest" | "map" | "open" | "info" | "export" | "verify" | "compact")),
        ) => c.to_owned(),
        _ => String::new(),
    };
    let context = |kind| e.get(kind).map(ToString::to_string).unwrap_or_default();
    let arg = context(ContextKind::InvalidArg);
    let option = arg.split(['=', ' ']).next().unwrap_or_default().to_owned();
    let value = context(ContextKind::InvalidValue);
    let name = if command.is_empty() {
        "everygraph"
    } else {
        &command
    };
    let what = match e.kind() {
        ErrorKind::UnknownArgument if arg.starts_with('-') => {
            unknown("option", &option, near_option(&option, &command))
        }
        // A shell writes the names of the files in the place of a pattern.
        ErrorKind::UnknownArgument if command == "ingest" => format!(
            "ingest takes one FILE, and {arg} is one more: many files are read as a folder, or as a \
             pattern in quotes."
        ),
        ErrorKind::UnknownArgument => {
            format!("{name} takes no {arg}; it is one argument too many.")
        }
        ErrorKind::InvalidSubcommand if verb.is_some() => {
            let asked = context(ContextKind::InvalidSubcommand);
            let near = nearest(&asked, names.iter().map(String::as_str)).map(str::to_owned);
            // One that another verb takes has its whole command.
            let of_another = || near_command(&asked).filter(|near| near.contains(' '));
            let near = near.or_else(of_another);
            let kind = match verb {
                Some("query") => "query",
                _ => "algorithm",
            };
            unknown(kind, &asked, near)
        }
        ErrorKind::InvalidSubcommand => {
            let asked = context(ContextKind::InvalidSubcommand);
            unknown("command", &asked, near_command(&asked))
        }
        ErrorKind::InvalidValue if value.is_empty() => format!("{option} needs a value."),
        ErrorKind::InvalidValue => {
            let valid = match e.get(ContextKind::ValidValue) {
                Some(clap::error::ContextValue::Strings(v)) => v.join(" or "),
                _ => String::new(),
            };
            format!("{option} takes {valid}, not {value}.")
        }
        ErrorKind::ValueValidation => {
            let reason = std::error::Error::source(e)
                .map(ToString::to_string)
                .unwrap_or_default();
            format!("{option} {value} is not {reason}.")
        }
        ErrorKind::MissingRequiredArgument => {
            // `<NODE>`, `<NODE>...`, `--k <N>`.
            let missing = arg.replace(['<', '>'], "");
            let a = if missing.starts_with('-') { "" } else { "a " };
            format!("{name} needs {a}{missing}.")
        }
        ErrorKind::MissingSubcommand | ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand => {
            format!("{name} needs a NAME: {}.", names.join(", "))
        }
        ErrorKind::TooManyValues | ErrorKind::NoEquals => format!("{option} takes no value."),
        ErrorKind::ArgumentConflict => {
            let other = context(ContextKind::PriorArg);
            format!(
                "{option} cannot be used with {}.",
                other.split(['=', ' ']).next().unwrap_or_default()
            )
        }
        _ => {
            let text = e.to_string();
            let first = text.lines().next().unwrap_or_default();
            let first = first.strip_prefix("error: ").unwrap_or(first);
            let mut first = first.to_owned();
            if let Some(c) = first.get_mut(..1) {
                c.make_ascii_uppercase();
            }
            format!("{}.", first.trim_end_matches('.'))
        }
    };
    let failure = usage(what, &command);
    if let (ErrorKind::InvalidSubcommand, Some(verb)) = (e.kind(), verb) {
        return failure.why(vec![format!("{verb} takes {}.", names.join(", "))]);
    }
    failure
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(args: &[&str]) -> String {
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        match parse(&args) {
            Err(failure) => failure.document()["message"].as_str().unwrap().to_owned(),
            Ok(_) => String::new(),
        }
    }

    /// Each usage error in the words of `docs/ux-contract.md` § 6.1. `explain` writes
    /// nothing and shows no progress, so it has no `--overwrite` or `--progress`.
    #[test]
    fn errors_are_said_in_the_words_of_the_contract() {
        let cases: &[(&[&str], &str)] = &[
            (
                &["verify", "--deeep", "a.eg"],
                "Unknown option --deeep: did you mean --deep?",
            ),
            (
                &["run", "pagerank", "g.eg", "--tpo=3"],
                "Unknown option --tpo: did you mean --top?",
            ),
            (&["frobnicate"], "Unknown command frobnicate."),
            (
                &["pagerank", "g.eg"],
                "Unknown command pagerank: did you mean everygraph run pagerank?",
            ),
            (
                &["ingset", "a.txt"],
                "Unknown command ingset: did you mean ingest?",
            ),
            (
                &["run", "pagernk", "g.eg"],
                "Unknown algorithm pagernk: did you mean pagerank?",
            ),
            (
                &["run", "khop", "g.eg", "a"],
                "Unknown algorithm khop: did you mean everygraph query khop?",
            ),
            (
                &["query", "has_edge", "g.eg", "a", "b"],
                "Unknown query has_edge: did you mean has-edge?",
            ),
            (&["query", "khop", "g.eg", "a"], "query khop needs --k N."),
            (
                &["run", "frobnicate", "g.eg"],
                "Unknown algorithm frobnicate.",
            ),
            (
                &["ingest", "a.txt", "--duplicates", "some"],
                "--duplicates takes events or collapse or sum, not some.",
            ),
            (
                &["ingest", "a.txt", "--time-unit", "ms"],
                "--time-unit is the unit of a time column: name it with --time.",
            ),
            (
                &["ingest", "a.txt", "--node-id", "address"],
                "--node-id is a column of the table of nodes: give the table with --nodes.",
            ),
            (
                &["ingest", "a.parquet", "b.parquet"],
                "ingest takes one FILE, and b.parquet is one more: many files are read as a \
                 folder, or as a pattern in quotes.",
            ),
            (
                &["ingest", "a.txt", "--memory", "8 parsecs"],
                "--memory 8 parsecs is not a size, such as 8GB.",
            ),
            (&["run", "bfs", "g.eg"], "run bfs needs a NODE."),
            (&["info"], "info needs a GRAPH."),
            (&["info", "a.eg", "--json=yes"], "--json takes no value."),
            (
                &["run", "pagerank", "g.eg", "--max-hops", "2"],
                "Unknown option --max-hops.",
            ),
            (
                &["ingest", "a.txt", "--directed", "--undirected"],
                "--directed cannot be used with --undirected.",
            ),
            (
                &["explain", "pagerank", "g.eg", "--overwrite", "plain"],
                "Unknown option --overwrite.",
            ),
            (
                &["explain", "pagerank", "g.eg", "--progress", "plain"],
                "Unknown option --progress.",
            ),
            (
                &["--json-usage", "run", "pagerank", "g.eg"],
                "--json-usage cannot be used with a command.",
            ),
        ];
        for (line, said) in cases {
            assert_eq!(message(line), *said, "{line:?}");
        }
        let said = message(&["--json-usage", "run"]);
        assert!(said.starts_with("run needs a NAME: "), "{said}");
    }

    #[test]
    fn the_short_options_are_the_same_on_every_command() {
        let args: Vec<OsString> = ["ingest", "a.txt", "-o", "b.eg", "-m", "2GB", "-t", "3"]
            .iter()
            .map(OsString::from)
            .collect();
        let Ok(Ok(Command::Ingest(ingest))) = parse(&args) else {
            panic!("ingest parses");
        };
        assert_eq!(ingest.common.out, Some(PathBuf::from("b.eg")));
        assert_eq!(ingest.common.memory.map(|m| m.bytes), Some(2_000_000_000));
        assert_eq!(ingest.on.threads.map(NonZeroUsize::get), Some(3));
    }
}
