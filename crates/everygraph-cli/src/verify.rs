// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `everygraph verify FILE [--deep] [--strict] [--json]` (`docs/api-sketch.md` § 5.1).
//!
//! The report is the command's result, intact or not, so it goes to standard output;
//! a damaged file exits with status 5. A file that cannot be read at all is an
//! `IoError` on standard error, status 1. A newest commit that cannot be read is a
//! warning on standard error, status 0, or 5 with `--strict` (`docs/api-sketch.md`
//! § 5.3).

use std::fmt::Write as _;
use std::io;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};

use everygraph_community::hierarchy;
use everygraph_core::{FileBytes, InsufficientBudget, Memory, ReadError, par};
use everygraph_engine::planner::Fixed;
use everygraph_format::container::Container;
use everygraph_format::verify::{Depth, Problem, Report, verify};
use everygraph_host::MapError;
use everygraph_host::message::{self, Warning, Way};
use everygraph_ingest::graph::Opening;
use everygraph_ingest::ids::{Dictionary, DictionaryError};
use everygraph_io::MmapSource;
use everygraph_map::layout;
use serde_json::{Value, json};

use crate::failure::{self, Failure};
use crate::machine::Machine;
use crate::output;
use crate::render::{Style, WIDTH, count, printable, wrap};

const HELP: &str = "\
Check that a graph file (.eg) is intact.

Usage
  everygraph verify FILE [--deep] [--strict] [--json]

Options
  --deep                every byte and every invariant; without it, the header,
                        the table of contents and the sections up to 1 MiB
  --strict              exit with status 5 also when the newest commit cannot
                        be read and the file reads as the one before
  --json                print the report as JSON, with nothing around it
  -h, --help            this text
  --                    what follows is the file, even if it starts with -

Exit status: 0 intact, 5 damaged or of another version, 1 the file cannot be
read, 2 a usage error, 4 not enough memory.
";

/// What the command was asked.
#[derive(Debug, clap::Args)]
#[command(override_help = HELP)]
pub(crate) struct Args {
    #[arg(value_name = "FILE")]
    file: PathBuf,
    #[arg(long)]
    deep: bool,
    #[arg(long)]
    strict: bool,
    #[arg(long)]
    json: bool,
}

/// Why the check could not be finished.
enum Stop {
    Io(io::Error),
    Memory(InsufficientBudget),
}

/// Runs the command; returns the exit status.
pub(crate) fn main(args: &Args) -> u8 {
    run(&args.file, args)
}

fn run(path: &Path, options: &Args) -> u8 {
    let shown = path.display().to_string();
    // What the other commands say of a file that they cannot open.
    let (map, unopened) = match everygraph_host::map(path) {
        Err(MapError::Io(e)) => {
            return (failure::io("read", path, &e).on_existing_file()).report(options.json);
        }
        Err(MapError::Container(e)) => (None, message::not_opened(&shown, &e)),
        Ok((_, map)) => (Some(map), None),
    };
    let file = map.as_ref().and_then(|map| Container::open(map).ok());
    // The budget of the process, on one thread: `EVERYGRAPH_MEMORY`, else the default (P-11);
    // one above the machine is a usage error (P-16), as for the other commands.
    let given = crate::args::environment();
    let asked = given.and_then(|given| Machine::probe().budget(given.as_ref()));
    let budgeted = asked.and_then(|asked| {
        let ledger = asked.admit(&needs(path, file.as_ref(), options.deep), path)?;
        Ok((asked.limits(), Memory::from(ledger)))
    });
    let (limits, memory) = match budgeted {
        Ok(budgeted) => budgeted,
        Err(failure) => return failure.by_variable().report(options.json),
    };
    // The checks run on the one thread the budget counts, not on the global pool, whose
    // threads would each take a buffer the budget does not hold.
    let checked = par::with_threads(NonZeroUsize::MIN, || check(path, options, &memory));
    let report = match checked {
        Err(e) => return failure::threads(&e).report(options.json),
        Ok(Ok(report)) => report,
        Ok(Err(Stop::Io(e))) => {
            return (failure::io("read", path, &e).on_existing_file()).report(options.json);
        }
        Ok(Err(Stop::Memory(e))) => {
            return failure::overrun("verify", limits, &e, None, false)
                .on_existing_file()
                .report(options.json);
        }
    };
    if let (Some(lost), Some(generation)) = (report.lost_generation, report.generation) {
        failure::warning(&Warning {
            message: format!("The newest commit, generation {lost}, could not be read."),
            why: format!(
                "The file reads as generation {generation}, which is whole. Generation {lost} \
                 is damaged, or its commit was cut short."
            ),
            ways: vec![Way::phrase("restore a copy of the file to get it back", "")],
            continuing: "Nothing was changed.".to_owned(),
            ..Warning::default()
        });
    }
    let printed = if options.json {
        output::document(&document(&shown, options.deep, &report))
    } else {
        let style = crate::render::stdout();
        output::print(&match unopened {
            Some(message) => {
                (Failure::of(message, failure::DAMAGED).on_existing_file()).text(style)
            }
            None => text(&shown, options.deep, &report, style),
        })
    };
    if let Err(failure) = printed {
        return failure.on_existing_file().report(options.json);
    }
    let lost = options.strict && report.lost_generation.is_some();
    if report.is_intact() && !lost {
        0
    } else {
        failure::DAMAGED
    }
}

/// What the check of the file at `path` takes: that of the identifiers of `file`, its graph,
/// when it is `deep`. The other checks take what the budget leaves them, and the report names
/// the ones that it does not hold.
fn needs(path: &Path, file: Option<&Container<&MmapSource>>, deep: bool) -> Fixed {
    let checked = file
        .filter(|_| deep)
        .map(|file| Opening::default().checked_identifiers(file));
    Fixed {
        operation: "verify",
        holds: checked.map_or(Vec::new(), |checked| checked.most().to_vec()),
        files: FileBytes::mapped(path.metadata().map_or(0, |file| file.len())),
        opens: false,
    }
}

fn check(path: &Path, options: &Args, memory: &Memory) -> Result<Report, Stop> {
    let io = |e: ReadError| Stop::Io(io::Error::other(e));
    let source = MmapSource::open(path).map_err(Stop::Io)?;
    let depth = if options.deep {
        Depth::Deep
    } else {
        Depth::Fast
    };
    let mut report = verify(&source, depth, memory).map_err(io)?;
    if options.deep {
        check_dictionary(&source, memory, &mut report)?;
        if let Ok(file) = Container::open(&source) {
            hierarchy::check(&file, memory, &mut report).map_err(io)?;
            layout::check(&file, memory, &mut report).map_err(io)?;
        }
    }
    Ok(report)
}

/// The identifier dictionary, when the file has one whose sections are undamaged: ids
/// and keys a bijection, one key per node of every adjacency.
fn check_dictionary(source: &MmapSource, memory: &Memory, report: &mut Report) -> Result<(), Stop> {
    let Ok(file) = Container::open(source) else {
        return Ok(());
    };
    if file.get("ids.header").is_none() {
        return Ok(());
    }
    if report
        .problems
        .iter()
        .any(|p| p.section.as_deref().is_none_or(|s| s.starts_with("ids.")))
    {
        report
            .unchecked
            .push("ids: the dictionary (a part it depends on is damaged)".to_owned());
        return Ok(());
    }
    let damaged = |report: &mut Report, e: DictionaryError| match e {
        DictionaryError::Budget(e) => Err(Stop::Memory(e)),
        DictionaryError::Read(e @ ReadError::Backend(_)) => Err(Stop::Io(io::Error::other(e))),
        e => {
            report.problem(Some("ids.header"), e.to_string());
            Ok(())
        }
    };
    let dictionary = match Dictionary::open(memory.accountant(), |name| file.section(name).ok()) {
        Ok(d) => d,
        Err(e) => return damaged(report, e),
    };
    if let Err(e) = dictionary.verify() {
        return damaged(report, e);
    }
    let keys = dictionary.len();
    let mismatched: Vec<String> = report
        .adjacencies
        .iter()
        .filter(|a| a.nodes != keys)
        .map(|a| {
            format!(
                "the dictionary has {keys} keys, but {} has {} nodes",
                a.name, a.nodes
            )
        })
        .collect();
    for what in mismatched {
        report.problem(Some("ids.header"), what);
    }
    Ok(())
}

/// One problem or note as a line: the section, then what is wrong.
fn line(p: &Problem) -> String {
    printable(&match &p.section {
        Some(section) => format!("{section}: {}", p.what),
        None => p.what.clone(),
    })
}

/// The text form: a headline, then labels and values, or the problems.
fn text(path: &str, deep: bool, report: &Report, style: Style) -> String {
    let label = |name: &str| style.dim(&format!("{name:<10}"));
    let path = printable(path);
    let mut t = String::new();
    if report.is_intact() {
        let _ = write!(
            t,
            "{} {}\n\n",
            style.ok(),
            style.bold(&format!("{path} is intact."))
        );
        let checked = if deep {
            format!(
                "every byte of {} sections and their structure",
                report.sections
            )
        } else {
            format!(
                "the header, the table of contents and {} of {} sections; --deep checks every \
                 byte",
                report.sections_hashed, report.sections
            )
        };
        let _ = writeln!(
            t,
            "{}",
            wrap(&format!("  {}", label("checked")), 12, &checked, WIDTH)
        );
        let _ = writeln!(
            t,
            "  {}{} bytes",
            label("hashed"),
            count(report.bytes_hashed)
        );
        if let Some(generation) = report.generation {
            let _ = writeln!(t, "  {}generation {}", label("commit"), count(generation));
        }
        for what in &report.unchecked {
            let _ = writeln!(
                t,
                "{}",
                wrap(
                    &format!("  {}", label("unchecked")),
                    12,
                    &printable(what),
                    WIDTH
                )
            );
        }
        for note in &report.notes {
            let _ = writeln!(
                t,
                "{}",
                wrap(&format!("  {}", label("note")), 12, &line(note), WIDTH)
            );
        }
        return t;
    }
    if report.generation.is_none() {
        // Not a container at all: there is nothing to restore or rebuild.
        let headline = format!("{path} is not an Everygraph graph file.");
        let _ = write!(t, "{} {}\n\n", style.error(), style.bold(&headline));
        for p in &report.problems {
            let _ = writeln!(t, "{}", wrap("  ", 4, &line(p), WIDTH));
        }
        t.push_str("\nNothing was changed.\n");
        return t;
    }
    let n = report.problems.len();
    let headline = format!(
        "{path} is damaged: {} problem{}.",
        count(n as u64),
        if n == 1 { "" } else { "s" }
    );
    let _ = write!(t, "{} {}\n\n", style.error(), style.bold(&headline));
    for p in &report.problems {
        let _ = writeln!(t, "{}", wrap("  ", 4, &line(p), WIDTH));
    }
    for note in &report.notes {
        let _ = writeln!(t, "{}", wrap("  note: ", 4, &line(note), WIDTH));
    }
    let _ = write!(
        t,
        "\n  Ways forward:\n    restore a copy of the file, or build it again from its input\n\n\
         Nothing was changed.\n"
    );
    t
}

/// The verify document (`docs/api-sketch.md` § 5.3, `urn:everygraph:schema:verify:1`).
fn document(path: &str, deep: bool, report: &Report) -> Value {
    let list = |problems: &[Problem]| -> Vec<Value> {
        problems
            .iter()
            .map(|p| json!({"section": p.section, "problem": p.what}))
            .collect()
    };
    json!({
        "schema": 1,
        "verify": path,
        "deep": deep,
        "intact": report.is_intact(),
        "generation": report.generation,
        "lost_generation": report.lost_generation,
        "sections": report.sections,
        "sections_hashed": report.sections_hashed,
        "bytes_hashed": report.bytes_hashed,
        "problems": list(&report.problems),
        "notes": list(&report.notes),
        "unchecked": report.unchecked,
    })
}
